// src/components/settings/AllowInquiriesToggle.tsx
import React, { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { AlertCircle } from 'lucide-react';
import { marketService } from '../../services/marketService';
import { APP_EVENTS, useAppEvent } from '../../utils/appEvents';
import { translateError, stringifyError } from '../../utils/errorHelper';
import { logger } from '../../utils/log';
import type { ProtectActionFn } from '../../utils/fileIo';

export interface AllowInquiriesToggleProps {
    /** Controlled mode (e.g. MarketplaceOptionsPanel) */
    allowInquiries?: boolean;
    activePublishedAdsCount?: number;
    disabled?: boolean;
    onToggle?: (next: boolean) => Promise<void> | void;
    /** Self-loading mode (SettingsView / ConnectionTab) */
    protectAction?: ProtectActionFn;
    onChanged?: () => void;
    inputId?: string;
    testId?: string;
    className?: string;
}

/**
 * Shared toggle controlling whether new people (outside the user's own address book)
 * can send inquiries via Online-Postfach, including for active listings.
 */
export const AllowInquiriesToggle: React.FC<AllowInquiriesToggleProps> = ({
    allowInquiries: controlledAllowInquiries,
    activePublishedAdsCount: controlledActiveAdsCount,
    disabled = false,
    onToggle,
    protectAction,
    onChanged,
    inputId = 'allowInquiriesToggle',
    testId = 'allow-inquiries-toggle',
    className = '',
}) => {
    const { t } = useTranslation();
    const isControlled = controlledAllowInquiries !== undefined && onToggle !== undefined;

    const [loadedAllowInquiries, setLoadedAllowInquiries] = useState<boolean>(true);
    const [loadedActiveAdsCount, setLoadedActiveAdsCount] = useState<number>(0);
    const [isAvailable, setIsAvailable] = useState<boolean>(() =>
        isControlled || typeof marketService.getMyMarketProfile === 'function',
    );
    const [isLoading, setIsLoading] = useState<boolean>(!isControlled);
    const [isSaving, setIsSaving] = useState<boolean>(false);
    const [errorMsg, setErrorMsg] = useState<string | null>(null);

    const mountedRef = useRef(true);
    const inFlightRef = useRef(false);
    const fetchSeqRef = useRef(0);

    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
        };
    }, []);

    const refreshFromBackend = useCallback(async () => {
        if (isControlled) return;
        if (typeof marketService.getMyMarketProfile !== 'function') {
            if (mountedRef.current) {
                setIsAvailable(false);
                setIsLoading(false);
            }
            return;
        }
        const seq = ++fetchSeqRef.current;
        try {
            const profile = await marketService.getMyMarketProfile();
            if (!mountedRef.current || seq !== fetchSeqRef.current) return;
            setLoadedAllowInquiries(Boolean(profile.allowInquiries));
            setLoadedActiveAdsCount(
                (profile.ads || []).filter((a) => a.published && a.status === 'active').length,
            );
            setIsAvailable(true);
        } catch (err) {
            if (!mountedRef.current || seq !== fetchSeqRef.current) return;
            logger.debug('AllowInquiriesToggle: getMyMarketProfile unavailable: ' + stringifyError(err));
            setIsAvailable(false);
        } finally {
            if (mountedRef.current && seq === fetchSeqRef.current) {
                setIsLoading(false);
            }
        }
    }, [isControlled]);

    useEffect(() => {
        if (!isControlled) {
            void refreshFromBackend();
        }
    }, [isControlled, refreshFromBackend]);

    useAppEvent(
        APP_EVENTS.MARKET_CARD_UPDATED,
        () => {
            if (!isControlled && !inFlightRef.current) {
                void refreshFromBackend();
            }
        },
        !isControlled,
    );

    const effectiveAllowInquiries = isControlled
        ? Boolean(controlledAllowInquiries)
        : loadedAllowInquiries;
    const effectiveActiveAdsCount = isControlled
        ? (controlledActiveAdsCount ?? 0)
        : loadedActiveAdsCount;
    const isInputDisabled =
        disabled || isSaving || (!isControlled && (isLoading || !isAvailable));

    const handleChange = async (next: boolean) => {
        if (inFlightRef.current || isInputDisabled) return;

        if (isControlled) {
            inFlightRef.current = true;
            setIsSaving(true);
            setErrorMsg(null);
            try {
                await onToggle(next);
            } catch (err) {
                if (mountedRef.current) {
                    logger.error('AllowInquiriesToggle: controlled update failed: ' + stringifyError(err));
                    setErrorMsg(translateError(err, t));
                }
            } finally {
                inFlightRef.current = false;
                if (mountedRef.current) setIsSaving(false);
            }
            return;
        }

        if (
            typeof marketService.getMyMarketProfile !== 'function' ||
            typeof marketService.saveMyMarketProfile !== 'function'
        ) {
            return;
        }

        const prev = loadedAllowInquiries;
        inFlightRef.current = true;
        setIsSaving(true);
        setErrorMsg(null);
        setLoadedAllowInquiries(next);

        try {
            const runSave = async (pwd: string | null) => {
                // Always re-fetch fresh profile immediately before saving so edits made
                // elsewhere on the Settings page (e.g. MyProfileCard) are never overwritten.
                const fresh = await marketService.getMyMarketProfile(pwd || undefined);
                return await marketService.saveMyMarketProfile(
                    {
                        profile: fresh.profile,
                        visibility: fresh.visibility,
                        skills: fresh.skills,
                        maxHops: fresh.maxHops,
                        validityYears: fresh.validityYears ?? 2,
                        allowInquiries: next,
                        published: fresh.published,
                    },
                    pwd || undefined,
                );
            };

            const saved = protectAction
                ? await protectAction(runSave, { requireFullAccess: true })
                : await runSave(null);

            if (!saved) {
                // User cancelled password/auth prompt — revert optimistic toggle cleanly.
                if (mountedRef.current) setLoadedAllowInquiries(prev);
                return;
            }

            if (mountedRef.current) {
                setLoadedAllowInquiries(Boolean(saved.allowInquiries));
                setLoadedActiveAdsCount(
                    (saved.ads || []).filter((a) => a.published && a.status === 'active').length,
                );
            }
            onChanged?.();
        } catch (err) {
            if (mountedRef.current) {
                setLoadedAllowInquiries(prev);
                logger.error('AllowInquiriesToggle: save failed: ' + stringifyError(err));
                setErrorMsg(translateError(err, t));
            }
        } finally {
            inFlightRef.current = false;
            if (mountedRef.current) setIsSaving(false);
        }
    };

    return (
        <div className={`space-y-2 ${className}`.trim()}>
            <label
                htmlFor={inputId}
                className={`flex items-start gap-3 p-3 rounded-xl bg-white/70 border border-theme-subtle transition-colors ${
                    isInputDisabled
                        ? 'opacity-70 cursor-not-allowed'
                        : 'hover:border-theme-primary/30 cursor-pointer'
                }`}
            >
                <input
                    type="checkbox"
                    id={inputId}
                    data-testid={testId}
                    checked={effectiveAllowInquiries}
                    disabled={isInputDisabled}
                    onChange={(e) => void handleChange(e.target.checked)}
                    className="mt-0.5 rounded accent-theme-primary cursor-pointer disabled:cursor-not-allowed"
                />
                <div className="min-w-0 flex-1">
                    <span className="text-xs font-bold text-theme-secondary leading-relaxed block">
                        {t(
                            'marketplace.allowInquiriesGeneralLabel',
                            'Anfragen von neuen Personen über Online-Postfach erlauben',
                        )}
                    </span>
                    <span className="block text-[11px] text-theme-light font-normal leading-snug mt-0.5">
                        {t(
                            'marketplace.allowInquiriesGeneralDesc',
                            'Wenn ausgeschaltet, können dir nur Personen aus deinem eigenen Adressbuch schreiben – auch auf deine Inserate. Zahlungen sind davon nicht betroffen.',
                        )}
                    </span>
                </div>
            </label>

            {!effectiveAllowInquiries && effectiveActiveAdsCount > 0 && (
                <div
                    role="status"
                    data-testid="allow-inquiries-active-ads-warning"
                    className="flex items-start gap-2 p-2.5 rounded-xl bg-amber-50 border border-amber-200 text-[11px] text-amber-900 leading-snug"
                >
                    <AlertCircle size={14} className="text-amber-600 shrink-0 mt-0.5" aria-hidden="true" />
                    <span>
                        {effectiveActiveAdsCount === 1
                            ? t(
                                  'marketplace.allowInquiriesDisabledActiveAdsWarningSingle',
                                  'Du hast 1 aktives Inserat – neue Interessenten können dir darüber aktuell nicht über das Online-Postfach schreiben.',
                              )
                            : t('marketplace.allowInquiriesDisabledActiveAdsWarning', {
                                  count: effectiveActiveAdsCount,
                                  defaultValue:
                                      'Du hast {{count}} aktive Inserate – neue Interessenten können dir darüber aktuell nicht über das Online-Postfach schreiben.',
                              })}
                    </span>
                </div>
            )}

            {errorMsg && (
                <p role="alert" className="text-[11px] text-rose-700 px-1">
                    {errorMsg}
                </p>
            )}
        </div>
    );
};

export default AllowInquiriesToggle;
