// src/components/ui/VoucherProtectionBadge.tsx
import React from 'react';
import { useTranslation } from 'react-i18next';
import { Clock, ShieldCheck, WifiOff } from 'lucide-react';
import {
    resolveVoucherProtectionKind,
    type VoucherProtectionKind,
} from '../../utils/voucherProtection';

export interface VoucherProtectionBadgeProps {
    isTestVoucher?: boolean;
    hasLayer2Anchor?: boolean;
    l2BackendKind?: 'none' | 'sync_lock' | 'hmnn' | string;
    pastL2Retention?: boolean;
    voucherStatus?: string;
    hideWhenQuarantined?: boolean;
    size?: 'xs' | 'sm' | 'md';
    testId?: string;
    className?: string;
}

const SIZE_STYLES: Record<'xs' | 'sm' | 'md', { badge: string; icon: number }> = {
    xs: { badge: 'px-1.5 py-0.5 text-[10px] gap-1', icon: 10 },
    sm: { badge: 'px-2 py-0.5 text-[10px] gap-1', icon: 11 },
    md: { badge: 'px-3 py-1 text-[10px] gap-1.5', icon: 12 },
};

const KIND_STYLES: Record<
    VoucherProtectionKind,
    { classes: string; Icon: React.ElementType; tooltipKey: string }
> = {
    online_postbox: {
        classes: 'bg-emerald-50 text-emerald-700 border border-emerald-200',
        Icon: ShieldCheck,
        tooltipKey: 'voucher.protection.tooltipOnline',
    },
    notary_cell: {
        classes: 'bg-indigo-50 text-indigo-700 border border-indigo-200',
        Icon: ShieldCheck,
        tooltipKey: 'voucher.protection.tooltipNotary',
    },
    offline_only: {
        classes: 'bg-slate-100 text-slate-600 border border-slate-200',
        Icon: WifiOff,
        tooltipKey: 'voucher.protection.tooltipOffline',
    },
    protection_expired: {
        classes: 'bg-amber-50 text-amber-800 border border-amber-200',
        Icon: Clock,
        tooltipKey: 'voucher.protection.tooltipExpired',
    },
};

/**
 * Displays a voucher's protection kind consistently in both Simple and Expert UI modes.
 */
export const VoucherProtectionBadge: React.FC<VoucherProtectionBadgeProps> = ({
    isTestVoucher,
    hasLayer2Anchor,
    l2BackendKind,
    pastL2Retention,
    voucherStatus,
    hideWhenQuarantined = false,
    size = 'sm',
    testId = 'voucher-card-l2-badge',
    className = '',
}) => {
    const { t } = useTranslation();

    if (hideWhenQuarantined && voucherStatus?.toLowerCase() === 'quarantined') {
        return null;
    }

    const kind = resolveVoucherProtectionKind({
        isTestVoucher,
        hasLayer2Anchor,
        l2BackendKind,
        pastL2Retention,
    });
    if (!kind) {
        return null;
    }

    const { classes, Icon, tooltipKey } = KIND_STYLES[kind];
    const sizeStyle = SIZE_STYLES[size];

    let label: string;
    if (kind === 'online_postbox') {
        label = t('voucher.card.onlineProtected');
    } else if (kind === 'notary_cell') {
        label = t('voucher.card.notaryProtected');
    } else if (kind === 'protection_expired') {
        label = t('voucher.card.protectionExpired');
    } else {
        label =
            size === 'xs'
                ? t('voucher.card.offlineCompact')
                : t('voucher.card.offlineOnly');
    }

    return (
        <span
            data-testid={testId}
            data-protection-kind={kind}
            title={t(tooltipKey)}
            className={`inline-flex items-center rounded-full font-bold whitespace-nowrap shrink-0 ${sizeStyle.badge} ${classes} ${className}`}
        >
            <Icon size={sizeStyle.icon} className="shrink-0" />
            <span>{label}</span>
        </span>
    );
};
