// src/components/common/CreatorBalanceBadge.tsx
import React from 'react';
import { useTranslation } from 'react-i18next';
import { Coins } from 'lucide-react';
import { formatAmount, getDecimalFractionLength } from '../../utils/format';
import type { ResolvedCreatorBalance } from '../../hooks/useCreatorBalances';

interface CreatorBalanceBadgeProps {
    balance: ResolvedCreatorBalance | null | undefined;
    compact?: boolean;
    className?: string;
}

/**
 * Calm, strictly positive local indicator showing spendable vouchers issued by a person.
 * Never renders when `activeCount === 0` so there is zero UI noise or nagging.
 */
export const CreatorBalanceBadge: React.FC<CreatorBalanceBadgeProps> = ({
    balance,
    compact = false,
    className = '',
}) => {
    const { t } = useTranslation();

    if (!balance || balance.activeCount <= 0) {
        return null;
    }

    const fractionLen = getDecimalFractionLength(balance.amount, true);
    const decimals = Math.min(4, fractionLen > 0 ? Math.max(2, fractionLen) : 0);
    const formatted = formatAmount(balance.amount, decimals);
    const extraSuffix =
        balance.extraStandardsCount && balance.extraStandardsCount > 0
            ? ` (+${balance.extraStandardsCount})`
            : '';
    const fullLabel = `${t('marketplace.hasBalanceFromPerson', {
        amount: formatted,
        currency: balance.unit,
        defaultValue: 'Du hast {{amount}} {{currency}} von dieser Person',
    })}${extraSuffix}`;
    const displayLabel = compact
        ? `${t('marketplace.hasBalanceFromPersonCompact', {
              amount: formatted,
              currency: balance.unit,
              defaultValue: '{{amount}} {{currency}}',
          })}${extraSuffix}`
        : fullLabel;

    return (
        <span
            data-testid="creator-balance-badge"
            title={compact ? fullLabel : undefined}
            aria-label={compact ? fullLabel : undefined}
            className={`inline-flex items-center rounded-full bg-emerald-50 text-emerald-800 border border-emerald-200 font-semibold ${
                compact ? 'gap-1 px-2 py-0.5 text-[10px]' : 'gap-1.5 px-2.5 py-0.5 text-[11px]'
            } ${className}`}
        >
            <Coins size={compact ? 11 : 12} className="text-emerald-600 shrink-0" aria-hidden="true" />
            <span>{displayLabel}</span>
        </span>
    );
};
