import React from 'react';
import { useTranslation } from 'react-i18next';
import { CheckCircle2, AlertTriangle, Info, X } from 'lucide-react';

export interface AlertBannerProps {
    variant?: 'success' | 'error' | 'warning' | 'info' | 'danger' | 'neutral';
    /** Optional heading (hidden when `compact` is true). */
    title?: React.ReactNode;
    tooltip?: string;
    compact?: boolean;
    children: React.ReactNode;
    icon?: React.ReactNode;
    /** Single or compact action control, rendered with `actions` in the wrapped bar below the message. */
    action?: React.ReactNode;
    /** Action buttons rendered in the wrapped bar below the message. */
    actions?: React.ReactNode;
    role?: 'alert' | 'status' | 'region';
    onDismiss?: () => void;
    dismissLabel?: string;
    className?: string;
    'data-testid'?: string;
}

const variantStyles: Record<
    NonNullable<AlertBannerProps['variant']>,
    { container: string; Icon: React.ComponentType<{ size?: number; className?: string }>; iconClass: string }
> = {
    success: {
        container: 'bg-emerald-50 border-emerald-200 text-emerald-800',
        Icon: CheckCircle2,
        iconClass: 'text-emerald-600 shrink-0',
    },
    error: {
        container: 'bg-rose-50 border-rose-200 text-rose-800',
        Icon: AlertTriangle,
        iconClass: 'text-rose-500 shrink-0',
    },
    danger: {
        container: 'bg-rose-50 border-rose-200 text-rose-800',
        Icon: AlertTriangle,
        iconClass: 'text-rose-500 shrink-0',
    },
    warning: {
        container: 'bg-amber-500/10 border-amber-500/25 text-amber-900',
        Icon: AlertTriangle,
        iconClass: 'text-amber-600 shrink-0',
    },
    info: {
        container: 'bg-blue-50 border-blue-200 text-blue-800',
        Icon: Info,
        iconClass: 'text-blue-600 shrink-0',
    },
    neutral: {
        container: 'bg-bg-app border-theme-subtle text-theme-light',
        Icon: Info,
        iconClass: 'text-theme-primary shrink-0',
    },
};

export function AlertBanner({
    variant = 'info',
    title,
    tooltip,
    compact = false,
    children,
    icon,
    action,
    actions,
    role = 'alert',
    onDismiss,
    dismissLabel,
    className = '',
    'data-testid': testId,
}: AlertBannerProps) {
    const { t } = useTranslation();
    const config = variantStyles[variant] ?? variantStyles.info;
    const DefaultIcon = config.Icon;
    const resolvedIcon =
        icon !== undefined
            ? icon
            : <DefaultIcon size={compact ? 12 : 18} className={config.iconClass} />;
    const closeText = dismissLabel ?? t('common.close', 'Close');

    return (
        <div
            role={role}
            title={tooltip}
            data-testid={testId}
            className={`${
                compact
                    ? 'px-2.5 py-1 rounded-lg border flex items-center justify-between gap-1.5'
                    : 'p-4 sm:p-5 rounded-2xl border flex items-start justify-between gap-3 animate-in fade-in duration-200'
            } ${config.container} ${className}`.trim()}
        >
            <div className={`flex ${compact ? 'items-center gap-1.5' : 'items-start gap-3'} min-w-0 flex-1`}>
                {resolvedIcon && (
                    <div className={compact ? 'shrink-0 inline-flex items-center' : 'shrink-0 mt-0.5'}>
                        {resolvedIcon}
                    </div>
                )}
                <div className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                    {title && !compact && (
                        <div className="font-black text-sm tracking-tight mb-1">
                            {title}
                        </div>
                    )}
                    <div
                        className={
                            compact
                                ? 'text-[11px] leading-tight truncate'
                                : `text-xs sm:text-sm leading-relaxed ${title ? 'font-normal' : 'font-semibold'}`
                        }
                    >
                        {children}
                    </div>
                    {(action || actions) && (
                        <div
                            data-testid={testId ? `${testId}-actions` : undefined}
                            className="flex flex-wrap items-center gap-2.5 pt-2.5 max-w-full"
                        >
                            {action}
                            {actions}
                        </div>
                    )}
                </div>
            </div>

            {onDismiss && (
                <button
                    type="button"
                    onClick={onDismiss}
                    className={`${
                        compact ? 'p-0.5' : 'p-1 -mr-1'
                    } rounded-lg text-current/60 hover:text-current hover:bg-black/5 transition-colors cursor-pointer shrink-0`}
                    aria-label={closeText}
                    title={closeText}
                >
                    <X size={compact ? 12 : 15} />
                </button>
            )}
        </div>
    );
}
