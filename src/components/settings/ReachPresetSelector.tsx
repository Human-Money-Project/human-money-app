// src/components/settings/ReachPresetSelector.tsx
import { useState, useEffect, useCallback, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { Info, AlertCircle } from 'lucide-react';
import { FrontendMyMarketProfile, ReachPresetDto } from '../../types';
import { settingsService } from '../../services/settingsService';
import { wotService } from '../../services/wotService';
import { marketService } from '../../services/marketService';
import { MY_PROFILE_UPDATED_EVENT } from '../../utils/syncEvents';
import { Advanced } from '../ui/Advanced';
import { HelpIcon } from '../ui/HelpIcon';
import { ReachChainSelector, ReachHops, normalizeReachHops } from './ReachChainSelector';
import { translateError, stringifyError } from '../../utils/errorHelper';
import { logger } from '../../utils/log';
import type { ProtectActionOptions } from '../../context/SessionContext';
import type { ProtectActionFn } from '../../utils/fileIo';

export type ReachScope = 'marketplace' | 'wot';

export interface ReachPresetSelectorProps {
    scope: ReachScope;
    /** Optional wrapper for password-protected actions in live mode. */
    protectAction?: ProtectActionFn;
    /** Called after a reach setting has changed in live mode. */
    onChanged?: (dto: ReachPresetDto) => void;
    /** Optional custom handler for updating WoT forwarding hops (1..3). */
    onWotMaxHopsChange?: (hops: number) => Promise<void> | void;
    /** Optional navigation callback to Sync settings when WoT sync is disabled. */
    onNavigateToSyncSettings?: () => void;
    /** Fallback initial values when tests mock only component-specific IPC calls. */
    initialOwnListMaxHops?: number;
    initialCardMaxHops?: number;
    /** Increment or change to trigger a refresh from backend (used when selectors share a view). */
    refreshTrigger?: number | string;
    showHeader?: boolean;
    /** Whether to show marketplace-side Expert controls (auto-load images) below the cards. */
    showExpertExtras?: boolean;
    disabled?: boolean;
    className?: string;
}

function isValidReachDto(res: unknown): res is ReachPresetDto {
    return Boolean(
        res &&
            typeof res === 'object' &&
            typeof (res as ReachPresetDto).ownListMaxHops === 'number' &&
            typeof (res as ReachPresetDto).cardMaxHops === 'number'
    );
}

export function ReachPresetSelector({
    scope,
    protectAction,
    onChanged,
    onWotMaxHopsChange,
    onNavigateToSyncSettings,
    initialOwnListMaxHops = 2,
    initialCardMaxHops = 2,
    refreshTrigger = 0,
    showHeader = true,
    showExpertExtras = true,
    disabled = false,
    className = '',
}: ReachPresetSelectorProps) {
    const { t } = useTranslation();

    const [dto, setDto] = useState<ReachPresetDto>(() => ({
        ownListMaxHops: initialOwnListMaxHops,
        cardMaxHops: initialCardMaxHops,
        cardPublished: true,
        shareMinLevel: 1,
        mediaAutoLoadMaxHops: 2,
        wotShareViaSync: true,
    }));
    const [isUpdating, setIsUpdating] = useState(false);
    const [errorMsg, setErrorMsg] = useState<string | null>(null);
    const mountedRef = useRef(true);
    const fetchSeqRef = useRef(0);

    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
        };
    }, []);

    const runProtected = useCallback(
        async <T,>(
            fn: (password: string | null) => Promise<T>,
            options?: ProtectActionOptions
        ): Promise<T | void> => {
            if (protectAction) {
                return await protectAction(fn, options);
            }
            return await fn(null);
        },
        [protectAction]
    );

    const refreshFromBackend = useCallback(async () => {
        if (typeof settingsService.getReachPreset !== 'function') return null;
        const seq = ++fetchSeqRef.current;
        try {
            const res = await settingsService.getReachPreset();
            if (mountedRef.current && seq === fetchSeqRef.current && isValidReachDto(res)) {
                setDto(res);
                return res;
            }
        } catch (err) {
            logger.debug('getReachPreset skipped or unavailable: ' + stringifyError(err));
        }
        return null;
    }, []);

    useEffect(() => {
        if (typeof settingsService.getReachPreset !== 'function') return;
        const seq = ++fetchSeqRef.current;
        settingsService
            .getReachPreset()
            .then((res) => {
                if (mountedRef.current && seq === fetchSeqRef.current && isValidReachDto(res)) {
                    setDto(res);
                }
            })
            .catch((err) => {
                logger.debug('getReachPreset mount fetch failed: ' + stringifyError(err));
            });
    }, [refreshTrigger]);

    useEffect(() => {
        const handleProfileUpdated = (ev: Event) => {
            const custom = ev as CustomEvent<FrontendMyMarketProfile | undefined>;
            if (custom.detail?.profile) {
                fetchSeqRef.current += 1;
                setDto((prev) => ({
                    ...prev,
                    cardMaxHops: normalizeReachHops(custom.detail!.maxHops),
                    cardPublished: Boolean(custom.detail!.published),
                }));
            } else {
                void refreshFromBackend();
            }
        };
        window.addEventListener(MY_PROFILE_UPDATED_EVENT, handleProfileUpdated);
        return () => {
            window.removeEventListener(MY_PROFILE_UPDATED_EVENT, handleProfileUpdated);
        };
    }, [refreshFromBackend]);

    const activeHops: ReachHops = normalizeReachHops(
        scope === 'marketplace' ? dto.cardMaxHops : dto.ownListMaxHops
    );

    const handleSelectHops = async (hops: 1 | 2 | 3) => {
        if (disabled || isUpdating || hops === activeHops) return;

        setIsUpdating(true);
        setErrorMsg(null);
        try {
            let executed = false;
            if (scope === 'marketplace') {
                await runProtected(async (pwd) => {
                    await marketService.setCardMaxHops(hops, pwd || undefined);
                    executed = true;
                });
            } else if (onWotMaxHopsChange) {
                await onWotMaxHopsChange(hops);
                executed = true;
            } else {
                await runProtected(async (pwd) => {
                    await wotService.setMaxHops(hops, pwd || null);
                    executed = true;
                });
            }

            if (!executed) return;

            const refreshed = await refreshFromBackend();
            if (refreshed) {
                onChanged?.(refreshed);
            } else {
                const patched: ReachPresetDto = {
                    ...dto,
                    ...(scope === 'marketplace' ? { cardMaxHops: hops } : { ownListMaxHops: hops }),
                };
                setDto(patched);
                onChanged?.(patched);
            }
        } catch (err) {
            logger.error(`Failed to update ${scope} reach: ` + stringifyError(err));
            setErrorMsg(translateError(err, t));
        } finally {
            setIsUpdating(false);
        }
    };

    const handleChangeMediaAutoLoad = async (maxHops: number) => {
        if (disabled || isUpdating) return;
        setIsUpdating(true);
        setErrorMsg(null);
        try {
            let executed = false;
            await runProtected(async (pwd) => {
                await settingsService.patchUiPreferences(
                    { mediaAutoLoadMaxHops: maxHops },
                    pwd || undefined
                );
                executed = true;
            });
            if (!executed) return;

            const refreshed = await refreshFromBackend();
            if (refreshed) {
                onChanged?.(refreshed);
            } else {
                const patched: ReachPresetDto = { ...dto, mediaAutoLoadMaxHops: maxHops };
                setDto(patched);
                onChanged?.(patched);
            }
        } catch (err) {
            logger.error('Failed to update media auto-load setting: ' + stringifyError(err));
            setErrorMsg(translateError(err, t));
        } finally {
            setIsUpdating(false);
        }
    };

    const headerTitleKey =
        scope === 'marketplace' ? 'marketplace.reachTitle' : 'contacts.wotReachTitle';
    const headerSubtitleKey =
        scope === 'marketplace' ? 'marketplace.reachSubtitle' : 'contacts.wotReachSubtitle';

    const showMarketplaceWotMismatch =
        scope === 'marketplace' &&
        dto.cardMaxHops === 3 &&
        (dto.ownListMaxHops < 2 || !dto.wotShareViaSync);

    const isCardPublished = dto.cardPublished ?? true;

    const showWotMarketplaceMismatch =
        scope === 'wot' && isCardPublished && dto.ownListMaxHops === 1 && dto.cardMaxHops === 3;

    return (
        <div
            className={`space-y-3 ${className}`}
            data-testid="reach-preset-selector"
            data-scope={scope}
        >
            <div className="space-y-3" data-testid={`reach-selector-${scope}`}>
                {showHeader && (
                    <div className="space-y-1">
                        <div className="flex items-center gap-2">
                            <h4 className="text-sm font-bold text-theme-secondary">
                                {t(headerTitleKey)}
                            </h4>
                            <HelpIcon topic="visibilityReach" size={14} />
                        </div>
                        <p className="text-xs text-theme-light leading-relaxed">
                            {t(headerSubtitleKey)}
                        </p>
                    </div>
                )}

                {errorMsg && (
                    <div className="p-3 bg-rose-50 border border-rose-200 text-rose-700 text-xs rounded-xl flex items-center justify-between gap-2">
                        <span>{errorMsg}</span>
                        <button
                            type="button"
                            onClick={() => setErrorMsg(null)}
                            className="text-rose-500 hover:text-rose-700 font-bold cursor-pointer"
                        >
                            ×
                        </button>
                    </div>
                )}

                <ReachChainSelector
                    scope={scope}
                    value={activeHops}
                    onChange={(hops) => void handleSelectHops(hops)}
                    disabled={disabled || isUpdating}
                    showHeader={false}
                />

                <div className="space-y-2">
                    {scope === 'wot' && (
                        <p
                            className="text-[11px] text-theme-light flex items-start gap-1.5 leading-relaxed"
                            data-testid="reach-reciprocal-hint"
                        >
                            <Info size={13} className="shrink-0 mt-0.5 text-theme-primary" />
                            <span>{t('settings.reachReciprocalHint')}</span>
                        </p>
                    )}

                    {scope === 'marketplace' && dto.cardMaxHops === 3 && (
                        <div
                            className="p-3 rounded-xl bg-amber-50 border border-amber-200 text-amber-900 text-xs flex items-start gap-2 leading-relaxed"
                            data-testid="reach-far-privacy-hint"
                        >
                            <AlertCircle size={15} className="shrink-0 mt-0.5 text-amber-600" />
                            <span>{t('settings.reachFarPrivacyHint')}</span>
                        </div>
                    )}

                    {showMarketplaceWotMismatch && (
                        <div
                            className="p-3 rounded-xl bg-bg-app border border-theme-subtle text-theme-secondary text-xs flex items-start gap-2 leading-relaxed"
                            data-testid="reach-marketplace-wot-hint"
                        >
                            <Info size={14} className="shrink-0 mt-0.5 text-theme-primary" />
                            <span>
                                {!dto.wotShareViaSync ? (
                                    <>
                                        {t('marketplace.reachWotSyncDisabledHint')}
                                        {onNavigateToSyncSettings && (
                                            <>
                                                {' '}
                                                <button
                                                    type="button"
                                                    onClick={onNavigateToSyncSettings}
                                                    data-testid="reach-open-sync-settings-link"
                                                    className="underline font-semibold text-theme-primary hover:opacity-80 cursor-pointer"
                                                >
                                                    {t('marketplace.openSyncSettingsLink')}
                                                </button>
                                            </>
                                        )}
                                    </>
                                ) : (
                                    t('marketplace.reachWotNarrowHint')
                                )}
                            </span>
                        </div>
                    )}

                    {showWotMarketplaceMismatch && (
                        <p
                            className="text-[11px] text-theme-light flex items-start gap-1.5 leading-relaxed"
                            data-testid="reach-wot-marketplace-hint"
                        >
                            <Info size={13} className="shrink-0 mt-0.5 text-theme-primary" />
                            <span>{t('contacts.wotReachCardFarHint')}</span>
                        </p>
                    )}
                </div>

                {scope === 'marketplace' && showExpertExtras && (
                    <Advanced>
                        <div className="pt-3 border-t border-theme-subtle/60">
                            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
                                <label
                                    htmlFor="reachMediaAutoLoadSelect"
                                    className="text-xs font-bold text-theme-secondary"
                                >
                                    {t('settings.reachCustomMediaLabel')}
                                </label>
                                <select
                                    id="reachMediaAutoLoadSelect"
                                    data-testid="media-auto-load-select"
                                    disabled={disabled || isUpdating}
                                    value={dto.mediaAutoLoadMaxHops}
                                    onChange={(e) =>
                                        handleChangeMediaAutoLoad(Number(e.target.value))
                                    }
                                    className="px-3 py-1.5 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary shrink-0 focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer"
                                >
                                    <option value={0}>{t('settings.mediaAutoLoad0')}</option>
                                    <option value={1}>{t('settings.mediaAutoLoad1')}</option>
                                    <option value={2}>{t('settings.mediaAutoLoad2')}</option>
                                    <option value={3}>{t('settings.mediaAutoLoad3')}</option>
                                </select>
                            </div>
                        </div>
                    </Advanced>
                )}
            </div>
        </div>
    );
}

export interface ReachSyncExpertControlsProps {
    protectAction?: ProtectActionFn;
    refreshTrigger?: number | string;
    onChanged?: (dto: ReachPresetDto) => void;
    disabled?: boolean;
}

export function ReachSyncExpertControls({
    protectAction,
    refreshTrigger = 0,
    onChanged,
    disabled = false,
}: ReachSyncExpertControlsProps) {
    const { t } = useTranslation();
    const [shareMinLevel, setShareMinLevel] = useState(1);
    const [mediaAutoLoadMaxHops, setMediaAutoLoadMaxHops] = useState(2);
    const [isUpdating, setIsUpdating] = useState(false);
    const [errorMsg, setErrorMsg] = useState<string | null>(null);
    const mountedRef = useRef(true);
    const fetchSeqRef = useRef(0);

    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
        };
    }, []);

    useEffect(() => {
        if (typeof settingsService.getReachPreset !== 'function') return;
        const seq = ++fetchSeqRef.current;
        settingsService
            .getReachPreset()
            .then((res) => {
                if (mountedRef.current && seq === fetchSeqRef.current && isValidReachDto(res)) {
                    setShareMinLevel(res.shareMinLevel);
                    setMediaAutoLoadMaxHops(res.mediaAutoLoadMaxHops);
                }
            })
            .catch((err) => {
                logger.debug('ReachSyncExpertControls fetch failed: ' + stringifyError(err));
            });
    }, [refreshTrigger]);

    const patchPref = async (patch: {
        shareMinLevel?: number;
        mediaAutoLoadMaxHops?: number;
    }) => {
        if (disabled || isUpdating) return;
        setIsUpdating(true);
        setErrorMsg(null);
        try {
            let executed = false;
            if (protectAction) {
                await protectAction(async (pwd) => {
                    await settingsService.patchUiPreferences(patch, pwd || undefined);
                    executed = true;
                });
            } else {
                await settingsService.patchUiPreferences(patch);
                executed = true;
            }
            if (!executed) return;

            if (patch.shareMinLevel !== undefined) setShareMinLevel(patch.shareMinLevel);
            if (patch.mediaAutoLoadMaxHops !== undefined) {
                setMediaAutoLoadMaxHops(patch.mediaAutoLoadMaxHops);
            }

            if (typeof settingsService.getReachPreset === 'function') {
                const seq = ++fetchSeqRef.current;
                const res = await settingsService.getReachPreset().catch(() => null);
                if (mountedRef.current && seq === fetchSeqRef.current && isValidReachDto(res)) {
                    setShareMinLevel(res.shareMinLevel);
                    setMediaAutoLoadMaxHops(res.mediaAutoLoadMaxHops);
                    onChanged?.(res);
                }
            }
        } catch (err) {
            logger.error('Failed to update sync reach preference: ' + stringifyError(err));
            setErrorMsg(translateError(err, t));
        } finally {
            setIsUpdating(false);
        }
    };

    return (
        <div className="space-y-3 pt-4 mt-4 border-t border-theme-subtle/50" data-testid="reach-sync-expert-controls">
            {errorMsg && (
                <div
                    className="p-3 bg-rose-50 border border-rose-200 text-rose-700 text-xs rounded-xl flex items-center justify-between gap-2"
                    data-testid="reach-sync-expert-error"
                >
                    <span>{errorMsg}</span>
                    <button
                        type="button"
                        onClick={() => setErrorMsg(null)}
                        className="text-rose-500 hover:text-rose-700 font-bold cursor-pointer"
                    >
                        ×
                    </button>
                </div>
            )}
            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
                <label htmlFor="shareMinLevel" className="text-xs font-bold text-theme-secondary">
                    {t('settings.reachCustomSyncAccessLabel')}
                </label>
                <select
                    id="shareMinLevel"
                    data-testid="reach-share-min-level-select"
                    disabled={disabled || isUpdating}
                    value={shareMinLevel}
                    onChange={(e) => patchPref({ shareMinLevel: Number(e.target.value) })}
                    className="px-3 py-1.5 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary shrink-0 focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer"
                >
                    <option value={0}>{t('contacts.trustLevel0')}</option>
                    <option value={1}>{t('contacts.trustLevel1')}</option>
                    <option value={2}>{t('contacts.trustLevel2')}</option>
                    <option value={3}>{t('contacts.trustLevel3')}</option>
                </select>
            </div>

            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2 pt-2 border-t border-theme-subtle/30">
                <label
                    htmlFor="reachMediaAutoLoadSelect"
                    className="text-xs font-bold text-theme-secondary"
                >
                    {t('settings.reachCustomMediaLabel')}
                </label>
                <select
                    id="reachMediaAutoLoadSelect"
                    data-testid="media-auto-load-select"
                    disabled={disabled || isUpdating}
                    value={mediaAutoLoadMaxHops}
                    onChange={(e) => patchPref({ mediaAutoLoadMaxHops: Number(e.target.value) })}
                    className="px-3 py-1.5 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary shrink-0 focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer"
                >
                    <option value={0}>{t('settings.mediaAutoLoad0')}</option>
                    <option value={1}>{t('settings.mediaAutoLoad1')}</option>
                    <option value={2}>{t('settings.mediaAutoLoad2')}</option>
                    <option value={3}>{t('settings.mediaAutoLoad3')}</option>
                </select>
            </div>
        </div>
    );
}
