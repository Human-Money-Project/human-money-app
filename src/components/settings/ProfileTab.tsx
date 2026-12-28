// src/components/settings/ProfileTab.tsx
import React, { useState, useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import {
    Clock,
    Fingerprint,
    Globe,
    User,
    Shield,
    ShieldCheck,
    Eye,
    EyeOff,
    CheckCircle2,
} from 'lucide-react';
import { Card } from '../ui/Card';
import { Advanced } from '../ui/Advanced';
import { LanguageSelector } from '../ui/LanguageSelector';
import { HelpIcon } from '../ui/HelpIcon';
import { TechId } from '../ui/TechId';
import { MyProfileCard } from '../profile/MyProfileCard';
import { UpdateSettingsCard } from './UpdateSettingsCard';
import { NetworkProtectionCard } from './NetworkProtectionCard';
import { StandardsManager } from '../standards/StandardsManager';
import { useSession } from '../../context/SessionContext';
import { useOptionalNavigation } from '../../context/NavigationContext';
import { AppConfigDto, PrivacyDefault, SecurityPolicyPatch } from '../../types';
import { settingsService } from '../../services/settingsService';
import { protectCommandOptions } from '../../services/commandPolicy';
import { logger } from '../../utils/log';
import { stringifyError, translateError } from '../../utils/errorHelper';
import {
    DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS,
    EXPIRY_WARNING_DAY_OPTIONS,
    EXPIRY_WARNING_SNOOZE_DAY_OPTIONS,
    VOUCHER_EXPIRING_SOON_DAYS,
} from '../../utils/walletEvents';

export interface ProfileTabProps {
    userId: string;
    config?: AppConfigDto | null;
    onPatchSecurityPolicy?: (patch: SecurityPolicyPatch) => Promise<boolean | void> | void;
    onConfigUpdated?: (newConfig: AppConfigDto) => void;
    appVersion?: string;
    isDevUnlocked?: boolean;
    initialOpenSection?: 'network' | 'standards';
}

export const ProfileTab: React.FC<ProfileTabProps> = ({
    userId,
    config,
    onPatchSecurityPolicy,
    onConfigUpdated,
    appVersion,
    isDevUnlocked = false,
    initialOpenSection,
}) => {
    const { t } = useTranslation();
    const { protectAction } = useSession();
    const nav = useOptionalNavigation();
    const [marketSendCardOnPayment, setMarketSendCardOnPayment] = useState<boolean>(
        config?.uiPreferences.marketSendCardOnPayment ?? false,
    );
    const [expiryWarningDays, setExpiryWarningDays] = useState<number>(
        config?.uiPreferences.expiryWarningDays ?? VOUCHER_EXPIRING_SOON_DAYS,
    );
    const [expiryWarningSnoozeDays, setExpiryWarningSnoozeDays] = useState<number>(
        config?.uiPreferences.expiryWarningSnoozeDays ?? DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS,
    );
    const [isSavingExpiryWarning, setIsSavingExpiryWarning] = useState(false);
    const [errorMsg, setErrorMsg] = useState<string | null>(null);
    const privacyDefault = config?.securityPolicy.privacyDefault;

    useEffect(() => {
        if (config) {
            setMarketSendCardOnPayment(config.uiPreferences.marketSendCardOnPayment ?? false);
            setExpiryWarningDays(
                config.uiPreferences.expiryWarningDays ?? VOUCHER_EXPIRING_SOON_DAYS,
            );
            setExpiryWarningSnoozeDays(
                config.uiPreferences.expiryWarningSnoozeDays ?? DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS,
            );
        }
    }, [config]);

    const handleSaveExpiryWarning = async (patch: {
        expiryWarningDays?: number;
        expiryWarningSnoozeDays?: number;
    }) => {
        if (isSavingExpiryWarning) return;
        const prevDays = expiryWarningDays;
        const prevSnooze = expiryWarningSnoozeDays;
        if (patch.expiryWarningDays !== undefined) {
            setExpiryWarningDays(patch.expiryWarningDays);
        }
        if (patch.expiryWarningSnoozeDays !== undefined) {
            setExpiryWarningSnoozeDays(patch.expiryWarningSnoozeDays);
        }
        setIsSavingExpiryWarning(true);
        setErrorMsg(null);
        try {
            const updatedUi = await protectAction(
                async (pwd) => {
                    return await settingsService.patchUiPreferences(patch, pwd || undefined);
                },
                protectCommandOptions('patch_ui_preferences'),
            );
            if (!updatedUi) {
                setExpiryWarningDays(prevDays);
                setExpiryWarningSnoozeDays(prevSnooze);
                return;
            }
            setExpiryWarningDays(updatedUi.expiryWarningDays ?? VOUCHER_EXPIRING_SOON_DAYS);
            setExpiryWarningSnoozeDays(
                updatedUi.expiryWarningSnoozeDays ?? DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS,
            );
            if (config && onConfigUpdated) {
                onConfigUpdated({ ...config, uiPreferences: updatedUi });
            }
        } catch (err) {
            logger.error(`Failed to save expiry warning settings: ${stringifyError(err)}`);
            setExpiryWarningDays(prevDays);
            setExpiryWarningSnoozeDays(prevSnooze);
            setErrorMsg(translateError(err, t));
        } finally {
            setIsSavingExpiryWarning(false);
        }
    };

    const expiryDayOptions: number[] = (EXPIRY_WARNING_DAY_OPTIONS as readonly number[]).includes(
        expiryWarningDays,
    )
        ? [...EXPIRY_WARNING_DAY_OPTIONS]
        : [...EXPIRY_WARNING_DAY_OPTIONS, expiryWarningDays].sort((a, b) => a - b);
    const expirySnoozeOptions: number[] = (
        EXPIRY_WARNING_SNOOZE_DAY_OPTIONS as readonly number[]
    ).includes(expiryWarningSnoozeDays)
        ? [...EXPIRY_WARNING_SNOOZE_DAY_OPTIONS]
        : [...EXPIRY_WARNING_SNOOZE_DAY_OPTIONS, expiryWarningSnoozeDays].sort((a, b) => a - b);

    const handleSaveSendCardToggle = async (val: boolean) => {
        const prev = marketSendCardOnPayment;
        setMarketSendCardOnPayment(val);
        setErrorMsg(null);
        try {
            const updatedUi = await protectAction(async (pwd) => {
                return await settingsService.patchUiPreferences(
                    { marketSendCardOnPayment: val },
                    pwd || undefined,
                );
            });
            if (updatedUi && config && onConfigUpdated) {
                onConfigUpdated({ ...config, uiPreferences: updatedUi });
            }
        } catch (err) {
            logger.error(`Failed to save marketSendCardOnPayment: ${stringifyError(err)}`);
            setMarketSendCardOnPayment(prev);
            setErrorMsg(translateError(err, t));
        }
    };

    return (
        <div id="settings-profile-section" className="space-y-6 animate-in fade-in slide-in-from-bottom-4 duration-500">
            {/* 1. Profil & Visitenkarte */}
            <Card header={
                <div className="flex items-center gap-2">
                    <User size={18} className="text-theme-primary" />
                    <span className="font-black text-xs uppercase tracking-widest">{t('settings.profileAndCardTitle')}</span>
                </div>
            }>
                <div className="space-y-4">
                    <MyProfileCard compact showSkills={false} />

                    {errorMsg && (
                        <div
                            role="alert"
                            className="p-3 bg-rose-50 border border-rose-200 text-rose-700 text-xs rounded-xl flex items-center justify-between"
                        >
                            <span>{errorMsg}</span>
                            <button type="button" onClick={() => setErrorMsg(null)} className="text-rose-500 hover:text-rose-700 font-bold ml-2">×</button>
                        </div>
                    )}

                    {/* Marketplace Send Card On Payment Toggle (Expert only) */}
                    <Advanced>
                        <div className="flex items-start gap-3 p-3 bg-white border border-theme-subtle rounded-xl hover:border-theme-primary/40 transition-colors pt-3">
                            <input
                                type="checkbox"
                                id="profileSendCardOnPayment"
                                checked={marketSendCardOnPayment}
                                onChange={(e) => handleSaveSendCardToggle(e.target.checked)}
                                className="mt-0.5 accent-theme-primary cursor-pointer"
                            />
                            <div className="flex-1">
                                <label htmlFor="profileSendCardOnPayment" className="text-xs font-medium text-theme-secondary leading-relaxed cursor-pointer">
                                    {t('settings.marketSendCardOnPayment')}
                                </label>
                                <label htmlFor="profileSendCardOnPayment" className="block text-[10px] text-theme-light/60 font-normal cursor-pointer">
                                    {t('settings.marketSendCardOnPaymentDesc')}
                                </label>
                                <p className="mt-1 text-[10px] text-amber-700 bg-amber-50/70 p-2 rounded-lg border border-amber-200/60 leading-relaxed">
                                    {t('settings.marketSendCardOnPaymentPrivacyNote')}
                                </p>
                            </div>
                        </div>
                    </Advanced>

                    {/* Language stays anchored inside Card 1 in both Simple and Expert modes */}
                    <div className="pt-3 border-t border-theme-subtle/50 flex flex-col sm:flex-row sm:items-center justify-between gap-3">
                        <div className="flex items-center gap-2">
                            <Globe size={15} className="text-theme-primary shrink-0" />
                            <span className="text-xs font-bold text-theme-secondary">
                                {t('settings.languageTitle')}
                            </span>
                        </div>
                        <LanguageSelector variant="select" />
                    </div>

                    {/* Voucher Expiry Warning (compact one-liner visible in Simple and Expert modes) */}
                    <div className="pt-3 border-t border-theme-subtle/50 flex flex-col sm:flex-row sm:items-center justify-between gap-2.5">
                        <div className="flex items-center gap-2 shrink-0">
                            <Clock size={15} className="text-theme-primary shrink-0" />
                            <span className="text-xs font-bold text-theme-secondary">
                                {t('settings.expiryWarningLabel')}
                            </span>
                            <HelpIcon topic="voucherExpiry" size={14} />
                        </div>
                        <div className="flex flex-wrap items-center gap-2 text-xs text-theme-light">
                            <label
                                htmlFor="expiryWarningDaysSelect"
                                className="inline-flex items-center gap-1.5"
                            >
                                <span>{t('settings.expiryWarningUnder')}</span>
                                <select
                                    id="expiryWarningDaysSelect"
                                    data-testid="expiry-warning-days-select"
                                    value={expiryWarningDays}
                                    disabled={isSavingExpiryWarning}
                                    onChange={(e) =>
                                        void handleSaveExpiryWarning({
                                            expiryWarningDays: Number(e.target.value),
                                        })
                                    }
                                    className="px-2 py-1 rounded-lg border border-theme-subtle bg-white text-xs font-semibold text-theme-secondary focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer disabled:opacity-50"
                                >
                                    {expiryDayOptions.map((days) => (
                                        <option key={days} value={days}>
                                            {days === 0
                                                ? t('settings.expiryWarningOff')
                                                : days === VOUCHER_EXPIRING_SOON_DAYS
                                                  ? t('settings.expiryWarningDaysDefaultOption', { days })
                                                  : t('settings.expiryWarningDaysOption', { days })}
                                        </option>
                                    ))}
                                </select>
                            </label>
                            <span className="text-theme-light/50" aria-hidden="true">·</span>
                            <label
                                htmlFor="expiryWarningSnoozeSelect"
                                className={`inline-flex items-center gap-1.5 ${
                                    expiryWarningDays === 0 ? 'opacity-50' : ''
                                }`}
                            >
                                <span>{t('settings.expiryWarningRepeat')}</span>
                                <select
                                    id="expiryWarningSnoozeSelect"
                                    data-testid="expiry-warning-snooze-select"
                                    value={expiryWarningSnoozeDays}
                                    disabled={isSavingExpiryWarning || expiryWarningDays === 0}
                                    onChange={(e) =>
                                        void handleSaveExpiryWarning({
                                            expiryWarningSnoozeDays: Number(e.target.value),
                                        })
                                    }
                                    className="px-2 py-1 rounded-lg border border-theme-subtle bg-white text-xs font-semibold text-theme-secondary focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed"
                                >
                                    {expirySnoozeOptions.map((days) => (
                                        <option key={days} value={days}>
                                            {days === DEFAULT_EXPIRY_WARNING_SNOOZE_DAYS
                                                ? t('settings.expiryWarningDaysDefaultOption', { days })
                                                : t('settings.expiryWarningDaysOption', { days })}
                                        </option>
                                    ))}
                                </select>
                            </label>
                        </div>
                    </div>

                    {/* User ID (DID) stays hidden in Simple mode */}
                    <Advanced>
                        <div className="pt-4 border-t border-theme-subtle/50 space-y-2">
                            <div className="flex items-center gap-2">
                                <Fingerprint size={15} className="text-theme-primary shrink-0" />
                                <span className="text-xs font-bold text-theme-secondary">
                                    {t('profile.userIdTitle')}
                                </span>
                                <HelpIcon topic="benutzerId" size={14} />
                            </div>
                            <TechId value={userId} kind="did" full className="py-1.5 px-3" />
                        </div>
                    </Advanced>
                </div>
            </Card>

            {/* 2. Privatsphäre beim Senden (Expert only) */}
            <Advanced>
                <div id="settings-privacy-section">
                    <Card
                        header={
                            <div className="flex items-center gap-2">
                                <Shield size={18} className="text-theme-primary" />
                                <span className="font-black text-xs uppercase tracking-widest">
                                    {t('settings.privacyProtocolsTitle')}
                                </span>
                                <HelpIcon topic="settingsPrivacy" size={15} />
                            </div>
                        }
                    >
                        <div className="space-y-4">
                            <p className="text-xs text-theme-light font-medium">
                                {t('settings.privacyProtocolsDescription')}
                            </p>
                            <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
                                {[
                                    {
                                        id: 'stealth',
                                        label: t('settings.privacyModeStealth'),
                                        icon: EyeOff,
                                        desc: t('settings.privacyModeStealthDesc'),
                                    },
                                    {
                                        id: 'public',
                                        label: t('settings.privacyModePublic'),
                                        icon: Eye,
                                        desc: t('settings.privacyModePublicDesc'),
                                    },
                                    {
                                        id: 'ask',
                                        label: t('settings.privacyModeInteractive'),
                                        icon: Fingerprint,
                                        desc: t('settings.privacyModeInteractiveDesc'),
                                    },
                                ].map((mode) => (
                                    <label
                                        key={mode.id}
                                        className={`relative flex flex-col p-4 rounded-2xl border-2 transition-all cursor-pointer group ${
                                            privacyDefault === mode.id
                                                ? 'bg-theme-primary/5 border-theme-primary shadow-sm'
                                                : 'bg-white border-theme-subtle hover:border-theme-primary/30'
                                        }`}
                                    >
                                        <input
                                            type="radio"
                                            name="privacyDefault"
                                            value={mode.id}
                                            checked={privacyDefault === mode.id}
                                            onChange={(e) =>
                                                void onPatchSecurityPolicy?.({
                                                    privacyDefault: e.target.value as PrivacyDefault,
                                                })
                                            }
                                            className="absolute opacity-0"
                                        />
                                        <mode.icon
                                            className={`mb-3 transition-colors ${
                                                privacyDefault === mode.id
                                                    ? 'text-theme-primary'
                                                    : 'text-theme-light group-hover:text-theme-secondary'
                                            }`}
                                            size={20}
                                        />
                                        <span
                                            className={`text-sm font-black tracking-tight ${
                                                privacyDefault === mode.id
                                                    ? 'text-theme-primary'
                                                    : 'text-theme-secondary'
                                            }`}
                                        >
                                            {mode.label}
                                        </span>
                                        <span className="text-[10px] font-medium text-theme-light mt-1">
                                            {mode.desc}
                                        </span>
                                        {privacyDefault === mode.id && (
                                            <div className="absolute top-3 right-3 text-theme-primary">
                                                <CheckCircle2 size={16} />
                                            </div>
                                        )}
                                    </label>
                                ))}
                            </div>
                        </div>
                    </Card>
                </div>
            </Advanced>

            {/* 3. Simple-only Updates, Diagnostics & deep-link fallbacks */}
            <Advanced
                fallback={
                    <div className="space-y-4">
                        {initialOpenSection === 'network' && (
                            <NetworkProtectionCard
                                config={config ?? null}
                                onConfigUpdated={onConfigUpdated}
                                isDevUnlocked={isDevUnlocked}
                                initialOpen={true}
                            />
                        )}

                        {initialOpenSection === 'standards' && (
                            <div id="settings-standards-section">
                                <Card
                                    header={
                                        <div className="flex items-center gap-2">
                                            <ShieldCheck size={18} className="text-theme-primary" />
                                            <span className="font-black text-xs uppercase tracking-widest">
                                                {t('standards.title')}
                                            </span>
                                        </div>
                                    }
                                >
                                    <StandardsManager />
                                </Card>
                            </div>
                        )}

                        {appVersion && <UpdateSettingsCard appVersion={appVersion} />}

                        {nav && (
                            <div className="pt-1 flex justify-center">
                                <button
                                    type="button"
                                    data-testid="simple-diagnostics-link"
                                    onClick={() => nav.navigate({ view: 'bug_report' })}
                                    className="text-xs font-medium text-theme-light hover:text-theme-primary underline-offset-2 hover:underline transition-colors cursor-pointer"
                                >
                                    {t('settings.openDiagnosticsLog')}
                                </button>
                            </div>
                        )}
                    </div>
                }
            >
                {null}
            </Advanced>
        </div>
    );
};

export default ProfileTab;
