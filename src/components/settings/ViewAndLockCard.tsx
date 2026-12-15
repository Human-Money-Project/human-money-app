// src/components/settings/ViewAndLockCard.tsx
import React, { useState, useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { SlidersHorizontal, Clock, CheckCircle2, AlertTriangle, LogOut } from 'lucide-react';
import { AppConfigDto, SecurityPolicyPatch } from '../../types';
import { Card } from '../ui/Card';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { UiModeToggle } from '../ui/UiModeToggle';

export interface SessionTimeoutControlProps {
    sessionTimeoutSeconds: number;
    onSaveTimeout: (seconds: number) => Promise<boolean | void> | void;
    inputId?: string;
    disabled?: boolean;
    hasQuickPin?: boolean;
}

const TIMEOUT_PRESET_MINUTES = [5, 15, 30, 60] as const;

export const SessionTimeoutControl: React.FC<SessionTimeoutControlProps> = ({
    sessionTimeoutSeconds,
    onSaveTimeout,
    inputId = 'sessionTimeoutMinutesInput',
    disabled = false,
    hasQuickPin = false,
}) => {
    const { t } = useTranslation();
    const committedMinutes = Math.floor((sessionTimeoutSeconds || 0) / 60);
    const [minutesText, setMinutesText] = useState<string>(String(committedMinutes));
    const [isSaving, setIsSaving] = useState(false);
    const [savedFeedback, setSavedFeedback] = useState(false);
    const savedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

    useEffect(() => {
        setMinutesText(String(Math.floor((sessionTimeoutSeconds || 0) / 60)));
    }, [sessionTimeoutSeconds]);

    useEffect(() => {
        return () => {
            if (savedTimerRef.current) clearTimeout(savedTimerRef.current);
        };
    }, []);

    const trimmed = minutesText.trim();
    const parsed = trimmed === '' ? NaN : Number(trimmed);
    const isValid = Number.isFinite(parsed) && parsed >= 0;
    const targetSeconds = isValid ? Math.floor(parsed) * 60 : sessionTimeoutSeconds;
    const isDirty = isValid && targetSeconds !== sessionTimeoutSeconds;

    const commitSeconds = async (seconds: number) => {
        if (isSaving || disabled) return;
        setIsSaving(true);
        if (savedTimerRef.current) clearTimeout(savedTimerRef.current);
        setSavedFeedback(false);
        let succeeded = false;
        try {
            const res = await onSaveTimeout(seconds);
            succeeded = res !== false;
            if (succeeded) {
                setSavedFeedback(true);
                savedTimerRef.current = setTimeout(() => setSavedFeedback(false), 2500);
            }
        } finally {
            if (!succeeded) {
                setMinutesText(String(Math.floor((sessionTimeoutSeconds || 0) / 60)));
            }
            setIsSaving(false);
        }
    };

    const handleSave = async () => {
        if (!isDirty || isSaving || disabled) return;
        await commitSeconds(targetSeconds);
    };

    const showZeroPinWarning = !hasQuickPin && (targetSeconds === 0 || sessionTimeoutSeconds === 0);

    return (
        <div className="space-y-3">
            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-4">
                <div className="space-y-1">
                    <label
                        htmlFor={inputId}
                        className="text-xs font-bold text-theme-secondary flex items-center gap-1.5"
                    >
                        <Clock size={14} className="text-theme-primary" />
                        <span>{t('settings.timeoutIntervalLabel')}</span>
                    </label>
                    <p className="text-[11px] text-theme-light/80 font-medium leading-relaxed">
                        {t('settings.timeoutIntervalDescription')}
                    </p>
                </div>
                <div className="flex items-center gap-2 w-full sm:w-auto shrink-0">
                    <div className="flex-1 min-w-0 sm:flex-none sm:w-28">
                        <Input
                            id={inputId}
                            type="number"
                            value={minutesText}
                            onChange={(e) => setMinutesText(e.target.value)}
                            onKeyDown={(e) => {
                                if (e.key === 'Enter') {
                                    e.preventDefault();
                                    void handleSave();
                                }
                            }}
                            min="0"
                            disabled={disabled || isSaving}
                            className="font-bold"
                        />
                    </div>
                    <Button
                        type="button"
                        size="sm"
                        data-testid="save-timeout-button"
                        onClick={() => void handleSave()}
                        disabled={!isDirty || isSaving || disabled}
                        className="shrink-0"
                    >
                        {t('common.save')}
                    </Button>
                </div>
            </div>

            {/* Quick preset chips */}
            <div className="flex flex-wrap items-center gap-1.5" data-testid="timeout-preset-chips">
                {TIMEOUT_PRESET_MINUTES.map((mins) => {
                    const active = sessionTimeoutSeconds === mins * 60 && !isDirty;
                    return (
                        <button
                            key={mins}
                            type="button"
                            disabled={disabled || isSaving}
                            onClick={() => {
                                setMinutesText(String(mins));
                                if (mins * 60 !== sessionTimeoutSeconds) {
                                    void commitSeconds(mins * 60);
                                }
                            }}
                            data-testid={`timeout-chip-${mins}`}
                            className={`px-2.5 py-1 rounded-full text-[11px] font-bold border transition-colors cursor-pointer disabled:opacity-50 ${
                                active
                                    ? 'bg-theme-primary text-white border-theme-primary'
                                    : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/40'
                            }`}
                        >
                            {t('settings.timeoutPresetMinutesChip', {
                                minutes: mins,
                                defaultValue: `${mins} Min.`,
                            })}
                        </button>
                    );
                })}
                {hasQuickPin && (
                    <button
                        type="button"
                        disabled={disabled || isSaving}
                        onClick={() => {
                            setMinutesText('0');
                            if (sessionTimeoutSeconds !== 0) {
                                void commitSeconds(0);
                            }
                        }}
                        data-testid="timeout-chip-0"
                        className={`px-2.5 py-1 rounded-full text-[11px] font-bold border transition-colors cursor-pointer disabled:opacity-50 ${
                            sessionTimeoutSeconds === 0 && !isDirty
                                ? 'bg-theme-primary text-white border-theme-primary'
                                : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/40'
                        }`}
                    >
                        {t('settings.timeoutAlwaysAskChip', 'Jedes Mal fragen (0)')}
                    </button>
                )}
                {savedFeedback && (
                    <span
                        data-testid="save-timeout-feedback"
                        className="inline-flex items-center gap-1 text-[11px] font-semibold text-emerald-700 ml-1"
                    >
                        <CheckCircle2 size={12} />
                        {t('common.saved', 'Gespeichert')}
                    </span>
                )}
            </div>

            {showZeroPinWarning && (
                <div
                    data-testid="timeout-zero-no-pin-warning"
                    className="p-2.5 rounded-xl bg-amber-50 border border-amber-200 text-[11px] text-amber-900 flex items-start gap-2"
                >
                    <AlertTriangle size={14} className="text-amber-600 shrink-0 mt-0.5" />
                    <span>
                        {t(
                            'settings.timeoutZeroNoPinWarning',
                            'Ohne Schnell-PIN musst du bei 0 Minuten für jede geschützte Aktion dein volles Hauptpasswort eingeben.'
                        )}
                    </span>
                </div>
            )}
        </div>
    );
};

export interface AutoLogoutControlProps {
    autoLogoutSeconds: number;
    autoLogoutOnHide: boolean;
    onSaveAutoLogout: (seconds: number) => Promise<boolean | void> | void;
    onToggleAutoLogoutOnHide: (enabled: boolean) => Promise<boolean | void> | void;
    inputId?: string;
    disabled?: boolean;
}

const AUTO_LOGOUT_PRESET_MINUTES = [5, 15, 30, 60] as const;

export const AutoLogoutControl: React.FC<AutoLogoutControlProps> = ({
    autoLogoutSeconds,
    autoLogoutOnHide,
    onSaveAutoLogout,
    onToggleAutoLogoutOnHide,
    inputId = 'autoLogoutMinutesInput',
    disabled = false,
}) => {
    const { t } = useTranslation();
    const committedMinutes = Math.floor((autoLogoutSeconds || 0) / 60);
    const [minutesText, setMinutesText] = useState<string>(String(committedMinutes));
    const [isSaving, setIsSaving] = useState(false);
    const [isTogglingHide, setIsTogglingHide] = useState(false);
    const [savedFeedback, setSavedFeedback] = useState(false);
    const savedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

    useEffect(() => {
        setMinutesText(String(Math.floor((autoLogoutSeconds || 0) / 60)));
    }, [autoLogoutSeconds]);

    useEffect(() => {
        return () => {
            if (savedTimerRef.current) clearTimeout(savedTimerRef.current);
        };
    }, []);

    const trimmed = minutesText.trim();
    const parsed = trimmed === '' ? NaN : Number(trimmed);
    const flooredMinutes = Number.isFinite(parsed) ? Math.floor(parsed) : NaN;
    const isValid = Number.isFinite(flooredMinutes) && (flooredMinutes === 0 || flooredMinutes >= 1);
    const targetSeconds = isValid ? flooredMinutes * 60 : autoLogoutSeconds;
    const isDirty = isValid && targetSeconds !== autoLogoutSeconds;

    const commitSeconds = async (seconds: number) => {
        if (isSaving || disabled) return;
        setIsSaving(true);
        if (savedTimerRef.current) clearTimeout(savedTimerRef.current);
        setSavedFeedback(false);
        let succeeded = false;
        try {
            const res = await onSaveAutoLogout(seconds);
            succeeded = res !== false;
            if (succeeded) {
                setSavedFeedback(true);
                savedTimerRef.current = setTimeout(() => setSavedFeedback(false), 2500);
            }
        } finally {
            if (!succeeded) {
                setMinutesText(String(Math.floor((autoLogoutSeconds || 0) / 60)));
            }
            setIsSaving(false);
        }
    };

    const handleSave = async () => {
        if (!isDirty || isSaving || disabled) return;
        await commitSeconds(targetSeconds);
    };

    const handleToggleOnHide = async () => {
        if (isTogglingHide || disabled) return;
        setIsTogglingHide(true);
        try {
            await onToggleAutoLogoutOnHide(!autoLogoutOnHide);
        } finally {
            setIsTogglingHide(false);
        }
    };

    return (
        <div className="space-y-4">
            <div className="space-y-3">
                <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-4">
                    <div className="space-y-1">
                        <label
                            htmlFor={inputId}
                            className="text-xs font-bold text-theme-secondary flex items-center gap-1.5"
                        >
                            <LogOut size={14} className="text-theme-primary" />
                            <span>{t('settings.autoLogoutLabel')}</span>
                        </label>
                        <p className="text-[11px] text-theme-light/80 font-medium leading-relaxed">
                            {t('settings.autoLogoutDescription')}
                        </p>
                    </div>
                    <div className="flex items-center gap-2 w-full sm:w-auto shrink-0">
                        <div className="flex-1 min-w-0 sm:flex-none sm:w-28">
                            <Input
                                id={inputId}
                                type="number"
                                value={minutesText}
                                onChange={(e) => setMinutesText(e.target.value)}
                                onKeyDown={(e) => {
                                    if (e.key === 'Enter') {
                                        e.preventDefault();
                                        void handleSave();
                                    }
                                }}
                                min="0"
                                disabled={disabled || isSaving}
                                className="font-bold"
                            />
                        </div>
                        <Button
                            type="button"
                            size="sm"
                            data-testid="save-auto-logout-button"
                            onClick={() => void handleSave()}
                            disabled={!isDirty || isSaving || disabled}
                            className="shrink-0"
                        >
                            {t('common.save')}
                        </Button>
                    </div>
                </div>

                <div className="flex flex-wrap items-center gap-1.5" data-testid="auto-logout-preset-chips">
                    {AUTO_LOGOUT_PRESET_MINUTES.map((mins) => {
                        const active = autoLogoutSeconds === mins * 60 && !isDirty;
                        return (
                            <button
                                key={mins}
                                type="button"
                                disabled={disabled || isSaving}
                                onClick={() => {
                                    setMinutesText(String(mins));
                                    if (mins * 60 !== autoLogoutSeconds) {
                                        void commitSeconds(mins * 60);
                                    }
                                }}
                                data-testid={`auto-logout-chip-${mins}`}
                                className={`px-2.5 py-1 rounded-full text-[11px] font-bold border transition-colors cursor-pointer disabled:opacity-50 ${
                                    active
                                        ? 'bg-theme-primary text-white border-theme-primary'
                                        : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/40'
                                }`}
                            >
                                {t('settings.timeoutPresetMinutesChip', {
                                    minutes: mins,
                                    defaultValue: `${mins} Min.`,
                                })}
                            </button>
                        );
                    })}
                    <button
                        type="button"
                        disabled={disabled || isSaving}
                        onClick={() => {
                            setMinutesText('0');
                            if (autoLogoutSeconds !== 0) {
                                void commitSeconds(0);
                            }
                        }}
                        data-testid="auto-logout-chip-0"
                        className={`px-2.5 py-1 rounded-full text-[11px] font-bold border transition-colors cursor-pointer disabled:opacity-50 ${
                            autoLogoutSeconds === 0 && !isDirty
                                ? 'bg-theme-primary text-white border-theme-primary'
                                : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/40'
                        }`}
                    >
                        {t('settings.autoLogoutNeverChip')}
                    </button>
                    {savedFeedback && (
                        <span
                            data-testid="save-auto-logout-feedback"
                            className="inline-flex items-center gap-1 text-[11px] font-semibold text-emerald-700 ml-1"
                        >
                            <CheckCircle2 size={12} />
                            {t('common.saved', 'Gespeichert')}
                        </span>
                    )}
                </div>
            </div>

            <div className="flex items-start justify-between gap-4 pt-3 border-t border-theme-subtle/40">
                <label htmlFor={`${inputId}-on-hide`} className="space-y-0.5 cursor-pointer">
                    <span className="text-xs font-bold text-theme-secondary block">
                        {t('settings.autoLogoutOnHideLabel')}
                    </span>
                    <span className="text-[11px] text-theme-light/80 font-medium leading-relaxed block">
                        {t('settings.autoLogoutOnHideDescription')}
                    </span>
                </label>
                <input
                    id={`${inputId}-on-hide`}
                    data-testid="auto-logout-on-hide-toggle"
                    type="checkbox"
                    role="switch"
                    aria-checked={autoLogoutOnHide}
                    checked={autoLogoutOnHide}
                    disabled={disabled || isTogglingHide}
                    onChange={() => void handleToggleOnHide()}
                    className="h-5 w-5 accent-theme-primary cursor-pointer shrink-0 mt-0.5"
                />
            </div>
        </div>
    );
};

export interface ViewAndLockCardProps {
    config: AppConfigDto | null;
    onPatchSecurityPolicy: (patch: SecurityPolicyPatch) => Promise<boolean | void> | void;
}

export const ViewAndLockCard: React.FC<ViewAndLockCardProps> = ({
    config,
    onPatchSecurityPolicy,
}) => {
    const { t } = useTranslation();

    return (
        <Card
            header={
                <div className="flex items-center gap-2">
                    <SlidersHorizontal size={18} className="text-theme-primary" />
                    <span className="font-black text-xs uppercase tracking-widest">
                        {t('settings.viewModeTitle')}
                    </span>
                </div>
            }
        >
            <div className="space-y-5">
                <div className="space-y-2.5">
                    <p className="text-xs text-theme-light leading-relaxed">
                        {t('settings.viewModeSubtitle')}
                    </p>
                    <UiModeToggle variant="full" />
                </div>

                <div className="pt-4 border-t border-theme-subtle/50">
                    <SessionTimeoutControl
                        inputId="viewAndLockTimeoutInput"
                        sessionTimeoutSeconds={config?.securityPolicy.sessionTimeoutSeconds ?? 600}
                        onSaveTimeout={(seconds) =>
                            onPatchSecurityPolicy({ sessionTimeoutSeconds: seconds })
                        }
                    />
                </div>
            </div>
        </Card>
    );
};

export default ViewAndLockCard;
