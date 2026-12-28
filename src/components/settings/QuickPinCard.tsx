// src/components/settings/QuickPinCard.tsx
import React, { useState, useEffect, useCallback, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import {
    KeyRound,
    ShieldCheck,
    Lock,
    LockOpen,
    CheckCircle2,
    Trash2,
} from 'lucide-react';
import { Card } from '../ui/Card';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { AlertBanner } from '../ui/AlertBanner';
import { DailyAccessBadges } from '../ui/DailyAccessBadges';
import {
    authService,
    buildBiometricPromptStrings,
    PinScope,
    ProfilePinStatusDto,
} from '../../services/authService';
import { useSession } from '../../context/SessionContext';
import { translateError } from '../../utils/errorHelper';

export interface QuickPinCardProps {
    onPinStatusChange?: (enabled: boolean) => void;
    footer?: React.ReactNode;
    titleKey?: string;
    /** Bumped by sibling AppAccessCard sections (e.g. password change) to reload PIN status. */
    pinResetVersion?: number;
}

export const QuickPinCard: React.FC<QuickPinCardProps> = ({
    onPinStatusChange,
    footer,
    titleKey = 'settings.quickPinTitle',
    pinResetVersion = 0,
}) => {
    const { t } = useTranslation();
    const { folderName, accessMode = 'full', elevateSession, refreshSessionStatus } = useSession();
    const onPinStatusChangeRef = useRef(onPinStatusChange);
    onPinStatusChangeRef.current = onPinStatusChange;

    const [status, setStatus] = useState<ProfilePinStatusDto | null>(null);
    const [isLoading, setIsLoading] = useState(true);

    // Enable / update PIN or Biometric form
    const [isConfiguring, setIsConfiguring] = useState(false);
    const [targetMethod, setTargetMethod] = useState<'pin' | 'biometric'>('pin');
    const [scope, setScope] = useState<PinScope>('dailyPay');
    const [pin, setPin] = useState('');
    const [confirmPin, setConfirmPin] = useState('');
    const [masterPassword, setMasterPassword] = useState('');
    const [isSaving, setIsSaving] = useState(false);

    // Disable PIN confirmation
    const [isDisablingOpen, setIsDisablingOpen] = useState(false);
    const [disablePassword, setDisablePassword] = useState('');
    const [isDisabling, setIsDisabling] = useState(false);

    const [errorMsg, setErrorMsg] = useState('');
    const [successMsg, setSuccessMsg] = useState('');

    const refreshStatus = useCallback(async () => {
        if (!folderName) {
            setIsLoading(false);
            return;
        }
        try {
            const dto = await authService.getProfilePinStatus?.(folderName);
            if (dto) {
                setStatus(dto);
                onPinStatusChangeRef.current?.(Boolean(dto.enabled));
                if (dto.scope) {
                    setScope(dto.scope);
                }
            }
        } catch {
            // Silently ignore if backend command not yet available in mock
        } finally {
            setIsLoading(false);
        }
    }, [folderName]);

    useEffect(() => {
        if (pinResetVersion >= 0) {
            refreshStatus();
        }
    }, [refreshStatus, pinResetVersion]);

    const sanitizePinInput = (val: string) => val.replace(/\D/g, '').slice(0, 8);

    const handleEnablePin = async (e: React.FormEvent) => {
        e.preventDefault();
        setErrorMsg('');
        setSuccessMsg('');

        if (targetMethod === 'biometric') {
            if (!masterPassword) {
                setErrorMsg(t('settings.pinMasterPasswordRequired'));
                return;
            }
            setIsSaving(true);
            try {
                const updated = await authService.enableProfileBiometric(
                    masterPassword,
                    folderName || undefined,
                    buildBiometricPromptStrings(t)
                );
                setStatus(updated);
                onPinStatusChange?.(Boolean(updated?.enabled));
                if (accessMode !== 'full' && elevateSession) {
                    await elevateSession(masterPassword).catch(() => undefined);
                }
                await refreshSessionStatus?.();
                setIsConfiguring(false);
                setMasterPassword('');
                setSuccessMsg(t('settings.biometricEnabledSuccess'));
            } catch (err) {
                setErrorMsg(translateError(err, t));
            } finally {
                setIsSaving(false);
            }
            return;
        }

        if (!/^\d{6,8}$/.test(pin)) {
            setErrorMsg(t('settings.pinValidationDigits'));
            return;
        }
        if (pin !== confirmPin) {
            setErrorMsg(t('settings.pinValidationMismatch'));
            return;
        }
        if (!masterPassword) {
            setErrorMsg(t('settings.pinMasterPasswordRequired'));
            return;
        }

        setIsSaving(true);
        try {
            const updated = await authService.enableProfilePin(
                masterPassword,
                pin,
                scope,
                folderName || undefined
            );
            setStatus(updated);
            onPinStatusChange?.(Boolean(updated?.enabled));
            if (accessMode !== 'full' && elevateSession) {
                await elevateSession(masterPassword).catch(() => undefined);
            }
            await refreshSessionStatus?.();
            setIsConfiguring(false);
            setPin('');
            setConfirmPin('');
            setMasterPassword('');
            setSuccessMsg(t('settings.pinEnabledSuccess'));
        } catch (err) {
            setErrorMsg(translateError(err, t));
        } finally {
            setIsSaving(false);
        }
    };

    const handleDisablePin = async (e: React.FormEvent) => {
        e.preventDefault();
        setErrorMsg('');
        setSuccessMsg('');

        if (!disablePassword) {
            setErrorMsg(t('settings.pinMasterPasswordRequired'));
            return;
        }

        setIsDisabling(true);
        try {
            if (status?.method === 'biometric') {
                await authService.disableProfileBiometric(disablePassword, folderName || undefined);
            } else {
                await authService.disableProfilePin(disablePassword, folderName || undefined);
            }
            setStatus({
                enabled: false,
                method: 'none',
                biometricAvailable: Boolean(status?.biometricAvailable),
                scope: null,
                failedAttempts: 0,
                maxAttempts: status?.maxAttempts ?? 5,
                remainingAttempts: status?.maxAttempts ?? 5,
                passwordCheckDue: false,
            });
            onPinStatusChange?.(false);
            await refreshSessionStatus?.();
            setIsDisablingOpen(false);
            setDisablePassword('');
            setSuccessMsg(
                status?.method === 'biometric'
                    ? t('settings.biometricDisabledSuccess')
                    : t('settings.pinDisabledSuccess')
            );
        } catch (err) {
            setErrorMsg(translateError(err, t));
        } finally {
            setIsDisabling(false);
        }
    };

    return (
        <Card
            header={
                <div className="flex items-center justify-between gap-2 w-full">
                    <div className="flex items-center gap-2 min-w-0">
                        <KeyRound size={18} className="text-theme-primary shrink-0" />
                        <span className="font-black text-xs uppercase tracking-widest">
                            {t(titleKey, 'App-Zugang & Sperre')}
                        </span>
                    </div>
                    {!isLoading && (
                        <DailyAccessBadges
                            method={status?.method ?? 'none'}
                            enabled={Boolean(status?.enabled)}
                            showDisabled={true}
                            containerTestId="quick-pin-status-badge"
                            scopeTestId="quick-pin-scope-badge"
                            methodTestId="quick-pin-method-badge"
                            size="sm"
                        />
                    )}
                </div>
            }
        >
            <div className="space-y-4">
                <p className="text-sm text-theme-secondary leading-relaxed">
                    {t('settings.quickPinDescription')}
                </p>

                {errorMsg && <AlertBanner variant="error">{errorMsg}</AlertBanner>}
                {successMsg && (
                    <AlertBanner variant="success">
                        <span className="flex items-center gap-2">
                            <CheckCircle2 size={16} />
                            {successMsg}
                        </span>
                    </AlertBanner>
                )}

                {!isConfiguring && !isDisablingOpen && (
                    <div className="flex flex-wrap items-center gap-3 pt-1">
                        {status?.biometricAvailable && (
                            <Button
                                type="button"
                                variant={status?.method === 'biometric' ? 'secondary' : 'primary'}
                                size="sm"
                                onClick={() => {
                                    setErrorMsg('');
                                    setSuccessMsg('');
                                    setTargetMethod('biometric');
                                    setIsConfiguring(true);
                                }}
                                data-testid="biometric-configure-btn"
                                className="gap-2"
                            >
                                <LockOpen size={15} />
                                <span>
                                    {status?.method === 'biometric'
                                        ? t('settings.biometricReenrollButton')
                                        : t('settings.biometricSetupButton')}
                                </span>
                            </Button>
                        )}
                        <Button
                            type="button"
                            variant={
                                status?.enabled || status?.biometricAvailable ? 'secondary' : 'primary'
                            }
                            size="sm"
                            onClick={() => {
                                setErrorMsg('');
                                setSuccessMsg('');
                                setTargetMethod('pin');
                                setIsConfiguring(true);
                            }}
                            data-testid="quick-pin-configure-btn"
                            className="gap-2"
                        >
                            <KeyRound size={15} />
                            <span>
                                {status?.enabled && status.method !== 'biometric'
                                    ? t('settings.pinChangeButton')
                                    : t('settings.pinSetupButton')}
                            </span>
                        </Button>

                        {status?.enabled && (
                            <Button
                                type="button"
                                variant="danger"
                                size="sm"
                                onClick={() => {
                                    setErrorMsg('');
                                    setSuccessMsg('');
                                    setIsDisablingOpen(true);
                                }}
                                data-testid="quick-pin-disable-open-btn"
                                className="gap-2"
                            >
                                <Trash2 size={15} />
                                <span>
                                    {status.method === 'biometric'
                                        ? t('settings.biometricDisableButton')
                                        : t('settings.pinDisableButton')}
                                </span>
                            </Button>
                        )}
                    </div>
                )}

                {isConfiguring && (
                    <form onSubmit={handleEnablePin} className="space-y-4 pt-2 border-t border-theme-subtle">
                        <div className="space-y-2">
                            <label className="text-xs font-bold text-theme-secondary uppercase tracking-wider block">
                                {t('settings.pinScopeLabel')}
                            </label>
                            <div className="p-3.5 rounded-xl border border-theme-primary bg-theme-primary/5">
                                <div className="flex items-center gap-2 font-bold text-sm text-theme-secondary">
                                    <ShieldCheck size={16} className="text-theme-primary shrink-0" />
                                    <span>
                                        {targetMethod === 'biometric'
                                            ? t('settings.biometricScopeDailyPayTitle')
                                            : t('settings.pinScopeDailyPayTitle')}
                                    </span>
                                </div>
                                <p className="text-xs text-theme-light mt-1">
                                    {t('settings.pinScopeDailyPayDesc')}
                                </p>
                            </div>
                        </div>

                        {targetMethod === 'biometric' ? (
                            <div className="space-y-1.5 text-xs text-theme-light leading-relaxed">
                                <p>{t('settings.biometricSetupOrderHint')}</p>
                                <p>{t('settings.biometricSetupReplaceHint')}</p>
                            </div>
                        ) : (
                        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                            <div>
                                <label htmlFor="quick-pin-input" className="text-xs font-bold text-theme-secondary block mb-1">
                                    {t('settings.pinInputLabel')}
                                </label>
                                <Input
                                    id="quick-pin-input"
                                    type="password"
                                    inputMode="numeric"
                                    autoComplete="off"
                                    maxLength={8}
                                    value={pin}
                                    onChange={(e) => setPin(sanitizePinInput(e.target.value))}
                                    placeholder={t('settings.pinInputPlaceholder')}
                                    data-testid="quick-pin-input"
                                />
                            </div>
                            <div>
                                <label htmlFor="quick-pin-confirm-input" className="text-xs font-bold text-theme-secondary block mb-1">
                                    {t('settings.pinConfirmLabel')}
                                </label>
                                <Input
                                    id="quick-pin-confirm-input"
                                    type="password"
                                    inputMode="numeric"
                                    autoComplete="off"
                                    maxLength={8}
                                    value={confirmPin}
                                    onChange={(e) => setConfirmPin(sanitizePinInput(e.target.value))}
                                    placeholder={t('settings.pinConfirmPlaceholder')}
                                    data-testid="quick-pin-confirm-input"
                                />
                            </div>
                        </div>
                        )}

                        <div>
                            <label htmlFor="quick-pin-master-pw" className="text-xs font-bold text-theme-secondary flex items-center gap-1.5 mb-1">
                                <Lock size={12} />
                                {t('settings.pinMasterPasswordLabel')}
                            </label>
                            <Input
                                id="quick-pin-master-pw"
                                type="password"
                                value={masterPassword}
                                onChange={(e) => setMasterPassword(e.target.value)}
                                placeholder={t('auth.enterAccessPassword')}
                                data-testid="quick-pin-master-password-input"
                            />
                        </div>

                        <div className="flex flex-wrap justify-end gap-2 pt-1">
                            <Button
                                type="button"
                                variant="secondary"
                                size="sm"
                                onClick={() => {
                                    setIsConfiguring(false);
                                    setPin('');
                                    setConfirmPin('');
                                    setMasterPassword('');
                                    setErrorMsg('');
                                }}
                                disabled={isSaving}
                            >
                                {t('common.cancel')}
                            </Button>
                            <Button
                                type="submit"
                                variant="primary"
                                size="sm"
                                disabled={
                                    isSaving ||
                                    !masterPassword ||
                                    (targetMethod === 'pin' && (pin.length < 6 || confirmPin.length < 6))
                                }
                                data-testid="quick-pin-save-btn"
                            >
                                {isSaving
                                    ? t('common.saving')
                                    : targetMethod === 'biometric'
                                      ? t('settings.biometricSetupButton')
                                      : t('settings.pinSaveButton')}
                            </Button>
                        </div>
                    </form>
                )}

                {isDisablingOpen && (
                    <form onSubmit={handleDisablePin} className="space-y-3 pt-2 border-t border-theme-subtle">
                        <p className="text-xs text-theme-light">
                            {status?.method === 'biometric'
                                ? t('settings.biometricDisableDesc')
                                : t('settings.pinDisableDesc')}
                        </p>
                        <div>
                            <label htmlFor="quick-pin-disable-pw" className="text-xs font-bold text-theme-secondary block mb-1">
                                {t('settings.pinMasterPasswordLabel')}
                            </label>
                            <Input
                                id="quick-pin-disable-pw"
                                type="password"
                                value={disablePassword}
                                onChange={(e) => setDisablePassword(e.target.value)}
                                placeholder={t('auth.enterAccessPassword')}
                                data-testid="quick-pin-disable-password-input"
                            />
                        </div>
                        <div className="flex flex-wrap justify-end gap-2">
                            <Button
                                type="button"
                                variant="secondary"
                                size="sm"
                                onClick={() => {
                                    setIsDisablingOpen(false);
                                    setDisablePassword('');
                                    setErrorMsg('');
                                }}
                                disabled={isDisabling}
                            >
                                {t('common.cancel')}
                            </Button>
                            <Button
                                type="submit"
                                variant="danger"
                                size="sm"
                                disabled={isDisabling || !disablePassword}
                                data-testid="quick-pin-disable-confirm-btn"
                            >
                                {status?.method === 'biometric'
                                    ? t('settings.biometricDisableButton')
                                    : t('settings.pinDisableButton')}
                            </Button>
                        </div>
                    </form>
                )}

                {footer}
            </div>
        </Card>
    );
};
