import React, { useId, useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { evaluatePasswordStrength } from '../../utils/passwordStrength';
import { Input } from './Input';

export interface PasswordPairFieldsProps {
    /** Current value of the primary password input. */
    password: string;
    /** Current value of the confirmation password input. */
    confirmPassword: string;
    /** Change handler for the primary password input. */
    onPasswordChange: (value: string) => void;
    /** Change handler for the confirmation password input. */
    onConfirmPasswordChange: (value: string) => void;
    /** Label for the primary password input. Defaults to `t('auth.password')`. */
    passwordLabel?: React.ReactNode;
    /** Label for the confirmation password input. Defaults to `t('auth.confirmPassword')`. */
    confirmLabel?: React.ReactNode;
    /** Placeholder for the primary password input. Defaults to `t('auth.passwordPlaceholder')`. */
    passwordPlaceholder?: string;
    /** Placeholder for the confirmation password input. Defaults to `t('auth.repeatPassword')`. */
    confirmPlaceholder?: string;
    /** Show eye visibility toggles on both inputs. Defaults to true. */
    showToggle?: boolean;
    /** Minimum password length attribute and length-check threshold. */
    minLength?: number;
    /** Optional hint slot rendered below the primary password input. */
    minLengthHint?: React.ReactNode;
    /** Optional custom mismatch error message. Defaults to `t('auth.passwordsDontMatch')`. */
    mismatchMessage?: React.ReactNode;
    /** Explicit override for showing mismatch feedback. Defaults to `confirmPassword.length > 0 && password !== confirmPassword`. */
    showMismatch?: boolean;
    /** Two-column grid on sm+ screens or vertical stack. Defaults to 'grid'. */
    layout?: 'grid' | 'stack';
    /** Mark inputs as required. */
    required?: boolean;
    /** Disable both inputs. */
    disabled?: boolean;
    /** Autocomplete hint forwarded to both inputs. Defaults to 'new-password'. */
    autoComplete?: string;
    /** Optional ID for the primary password input. */
    passwordId?: string;
    /** Optional ID for the confirmation password input. */
    confirmId?: string;
    /** Optional test ID for the primary password input. */
    passwordTestId?: string;
    /** Optional test ID for the confirmation password input. */
    confirmTestId?: string;
    /** Optional ref forwarded to the primary password input. */
    passwordRef?: React.Ref<HTMLInputElement>;
    /** Render the local motivational strength meter. Defaults to `minLength === 8`. */
    showStrengthMeter?: boolean;
    /** Additional CSS classes for the outer wrapper. */
    className?: string;
}

/**
 * Controlled password and confirmation input pair with optional visibility toggles,
 * mismatch feedback, and a minimum-length hint slot.
 */
export const PasswordPairFields: React.FC<PasswordPairFieldsProps> = ({
    password,
    confirmPassword,
    onPasswordChange,
    onConfirmPasswordChange,
    passwordLabel,
    confirmLabel,
    passwordPlaceholder,
    confirmPlaceholder,
    showToggle = true,
    minLength,
    minLengthHint,
    mismatchMessage,
    showMismatch,
    layout = 'grid',
    required = false,
    disabled = false,
    autoComplete = 'new-password',
    passwordId,
    confirmId,
    passwordTestId,
    confirmTestId,
    passwordRef,
    showStrengthMeter,
    className = '',
}) => {
    const { t } = useTranslation();
    const generatedId = useId();

    const resolvedPasswordId = passwordId ?? `${generatedId}-password`;
    const resolvedConfirmId = confirmId ?? `${generatedId}-confirm`;

    const isMismatch = showMismatch ?? (confirmPassword.length > 0 && password !== confirmPassword);
    const isBelowMinLength = minLength !== undefined && minLength > 0 && password.length > 0 && password.length < minLength;
    const renderStrengthMeter = showStrengthMeter ?? minLength === 8;
    const strength = useMemo(
        () => (renderStrengthMeter ? evaluatePasswordStrength(password) : null),
        [renderStrengthMeter, password],
    );
    const strengthBarColors: Record<number, string> = {
        0: 'bg-rose-400',
        1: 'bg-rose-500',
        2: 'bg-amber-500',
        3: 'bg-emerald-500',
        4: 'bg-emerald-600',
    };
    const strengthLabels: Record<string, string> = {
        too_short: t('auth.passwordStrength.too_short'),
        weak: t('auth.passwordStrength.weak'),
        fair: t('auth.passwordStrength.fair'),
        strong: t('auth.passwordStrength.strong'),
        very_strong: t('auth.passwordStrength.very_strong'),
    };
    const strengthTips: Record<string, string> = {
        usePassphrase: t('auth.passwordStrength.tip_usePassphrase'),
        avoidPhoneCode: t('auth.passwordStrength.tip_avoidPhoneCode'),
        addLength: t('auth.passwordStrength.tip_addLength'),
    };
    const strengthLabelColors: Record<string, string> = {
        too_short: 'text-rose-700',
        weak: 'text-rose-700',
        fair: 'text-amber-700',
        strong: 'text-emerald-700',
        very_strong: 'text-emerald-800',
    };

    const resolvedHint =
        minLengthHint !== undefined
            ? minLengthHint
            : minLength === 8
              ? t('auth.passwordMinChars')
              : undefined;

    return (
        <div className={`space-y-2 ${className}`}>
            <div className={layout === 'grid' ? 'grid grid-cols-1 sm:grid-cols-2 gap-4' : 'space-y-4'}>
                <div className="space-y-1.5">
                    <label
                        htmlFor={resolvedPasswordId}
                        className="block text-xs font-bold text-theme-secondary"
                    >
                        {passwordLabel ?? t('auth.password')}
                    </label>
                    <Input
                        ref={passwordRef}
                        id={resolvedPasswordId}
                        data-testid={passwordTestId}
                        type="password"
                        showToggle={showToggle}
                        value={password}
                        onChange={(e) => onPasswordChange(e.target.value)}
                        placeholder={passwordPlaceholder ?? t('auth.passwordPlaceholder')}
                        minLength={minLength}
                        required={required}
                        disabled={disabled}
                        autoComplete={autoComplete}
                        aria-invalid={isBelowMinLength || undefined}
                        className={isBelowMinLength ? 'border-amber-400 focus:border-amber-500 focus:ring-amber-500/20' : ''}
                    />
                    {resolvedHint && (
                        <p
                            data-testid="password-minlength-hint"
                            className={`text-[11px] leading-snug ${
                                isBelowMinLength ? 'text-amber-700 font-medium' : 'text-theme-light'
                            }`}
                        >
                            {resolvedHint}
                        </p>
                    )}
                    {strength && strength.level !== 'empty' && (
                        <div className="space-y-1 pt-0.5" data-testid="password-strength-meter">
                            <div className="flex items-center gap-1" aria-hidden="true">
                                {[1, 2, 3, 4].map((segment) => (
                                    <span
                                        key={segment}
                                        className={`h-1 flex-1 rounded-full transition-colors ${
                                            strength.score >= segment
                                                ? strengthBarColors[strength.score]
                                                : 'bg-slate-200'
                                        }`}
                                    />
                                ))}
                            </div>
                            <div className="flex flex-wrap items-center justify-between gap-x-2 text-[11px] leading-snug">
                                <span
                                    data-testid="password-strength-label"
                                    className={`font-semibold ${strengthLabelColors[strength.level] ?? 'text-theme-light'}`}
                                >
                                    {strengthLabels[strength.level]}
                                </span>
                                {strength.tips.length > 0 && (
                                    <span className="text-theme-light">
                                        {strengthTips[strength.tips[0]]}
                                    </span>
                                )}
                            </div>
                        </div>
                    )}
                </div>

                <div className="space-y-1.5">
                    <label
                        htmlFor={resolvedConfirmId}
                        className="block text-xs font-bold text-theme-secondary"
                    >
                        {confirmLabel ?? t('auth.confirmPassword')}
                    </label>
                    <Input
                        id={resolvedConfirmId}
                        data-testid={confirmTestId}
                        type="password"
                        showToggle={showToggle}
                        value={confirmPassword}
                        onChange={(e) => onConfirmPasswordChange(e.target.value)}
                        placeholder={confirmPlaceholder ?? t('auth.repeatPassword')}
                        minLength={minLength}
                        required={required}
                        disabled={disabled}
                        autoComplete={autoComplete}
                        aria-invalid={isMismatch || undefined}
                        className={isMismatch ? 'border-theme-error focus:border-theme-error focus:ring-theme-error/20' : ''}
                    />
                </div>
            </div>

            {isMismatch && (
                <p
                    role="alert"
                    data-testid="password-mismatch-error"
                    className="text-xs font-semibold text-theme-error"
                >
                    {mismatchMessage ?? t('auth.passwordsDontMatch')}
                </p>
            )}
        </div>
    );
};
