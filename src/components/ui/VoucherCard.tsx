import React, { useCallback } from 'react';
import { useTranslation } from 'react-i18next';
import { 
    CheckCircle2, 
    Clock, 
    ShieldAlert, 
    History,
    ArrowUpRight,
    FileSignature,
    ChevronDown,
} from "lucide-react";
import { VoucherSummary, VoucherStatus } from "../../types";
import { Card } from "./Card";
import { Button } from "./Button";
import { TrustBadge } from "./TrustBadge";
import { VoucherProtectionBadge } from "./VoucherProtectionBadge";
import { Advanced } from "./Advanced";
import { formatAmount, formatDate, getDecimalFractionLength, parseDecimalToScaledBigInt } from "../../utils/format";
import { useStandardUnits } from "../../hooks/useStandardUnits";
import { UserAvatar } from "./UserAvatar";

interface VoucherCardProps {
    voucher: VoucherSummary;
    mode?: 'view' | 'select' | 'adjustable';
    isSelected?: boolean;
    selectedAmount?: string;
    onToggleSelect?: (voucher: VoucherSummary) => void;
    onAmountChange?: (voucherId: string, amount: string, maxAmount: string) => void;
    isExpanded?: boolean;
    onToggleExpand?: (voucherId: string) => void;
    onOpen?: (voucherId: string) => void;
    showStatus?: boolean;
    precision?: number;
    children?: React.ReactNode;
    onRequestSignature?: (voucherId: string, e: React.MouseEvent) => void;
}

function getVoucherStatus(status: VoucherStatus | string): { name: string; color: string; bgColor: string; icon: React.ElementType } {
    if (!status) {
        return { name: 'unknown', color: 'text-gray-600', bgColor: 'bg-gray-100', icon: Clock };
    }
    const statusName = (typeof status === 'string' ? status : (Object.keys(status)[0] || 'unknown')).toLowerCase();
    
    switch (statusName) {
        case 'active':
            return { name: 'active', color: 'text-emerald-600', bgColor: 'bg-emerald-50', icon: CheckCircle2 };
        case 'quarantined':
            return { name: 'quarantined', color: 'text-rose-600', bgColor: 'bg-rose-50', icon: ShieldAlert };
        case 'archived':
            return { name: 'archived', color: 'text-gray-600', bgColor: 'bg-gray-100', icon: History };
        case 'endorsed':
            return { name: 'endorsed', color: 'text-indigo-600', bgColor: 'bg-indigo-50', icon: FileSignature };
        case 'expired':
            return { name: 'expired', color: 'text-orange-600', bgColor: 'bg-orange-50', icon: Clock };
        case 'incomplete':
            return { name: 'incomplete', color: 'text-amber-600', bgColor: 'bg-amber-50', icon: Clock };
        case 'pending_reconciliation':
            return { name: 'pending_reconciliation', color: 'text-amber-700', bgColor: 'bg-amber-50', icon: Clock };
        default:
            return { name: statusName, color: 'text-gray-600', bgColor: 'bg-gray-100', icon: Clock };
    }
}

export const VoucherCard = React.memo(({
    voucher,
    mode = 'view',
    isSelected = false,
    selectedAmount,
    onToggleSelect,
    onAmountChange,
    isExpanded = false,
    onToggleExpand,
    onOpen,
    showStatus = true,
    precision = 2,
    children,
    onRequestSignature
}: VoucherCardProps) => {
    const { t } = useTranslation();
    const { formatUnit } = useStandardUnits();
    const { name: statusName, color, bgColor, icon: StatusIcon } = getVoucherStatus(voucher.status);

    const getStatusLabel = (status: string) => {
        switch (status.toLowerCase()) {
            case 'active':
                return t('voucher.statusActive');
            case 'archived':
                return t('voucher.statusArchived');
            case 'endorsed':
                return t('voucher.statusEndorsed');
            case 'expired':
                return t('voucher.statusExpired');
            case 'incomplete':
                return t('voucher.statusIncomplete');
            case 'quarantined':
                return t('voucher.statusQuarantined');
            case 'pending_reconciliation':
                return t('voucher.statusPendingReconciliation');
            default:
                return t('voucher.statusUnknown');
        }
    };
    
    const handleCardClick = useCallback(() => {
        if (mode === 'select' || mode === 'adjustable') {
            onToggleSelect?.(voucher);
        } else if (onToggleExpand) {
            onToggleExpand(voucher.localInstanceId);
        } else if (onOpen) {
            onOpen(voucher.localInstanceId);
        }
    }, [mode, voucher, onToggleSelect, onToggleExpand, onOpen]);

    const displayAmount = (mode === 'adjustable' && isSelected && selectedAmount !== undefined) 
        ? selectedAmount 
        : voucher.currentAmount;
    const isSelectable = mode === 'select' || mode === 'adjustable';
    const isArchivedView = mode === 'view' && statusName === 'archived';

    return (
        <div className="relative group">
            {voucher.isTestVoucher && (
                <div className="absolute inset-0 flex items-center justify-center pointer-events-none z-20 overflow-hidden rounded-3xl">
                    <span className="text-[60px] font-black text-rose-500/10 -rotate-12 select-none uppercase tracking-[0.5em]">{t('voucher.mode.test').toUpperCase()}</span>
                </div>
            )}
            
            <Card 
                variant="default"
                className={`p-0 overflow-hidden transition-all duration-500 ${
                    isArchivedView ? 'opacity-80 hover:opacity-100' : ''
                } ${
                    isSelectable || (mode === 'view' && onOpen && !onToggleExpand) ? 'cursor-pointer hover:border-theme-primary/50' : ''
                } ${
                    isExpanded ? 'ring-2 ring-theme-primary ring-offset-4 ring-offset-bg-app' : ''
                } ${
                    isSelected ? 'bg-theme-primary/5 border-theme-primary ring-4 ring-theme-primary/10' : ''
                }`}
                hover={!isExpanded && mode === 'view'}
                onClick={handleCardClick}
                role={isSelectable ? 'button' : undefined}
                tabIndex={isSelectable ? 0 : undefined}
                aria-pressed={isSelectable ? isSelected : undefined}
                onKeyDown={
                    isSelectable
                        ? (e) => {
                              if (e.target === e.currentTarget && (e.key === 'Enter' || e.key === ' ')) {
                                  e.preventDefault();
                                  handleCardClick();
                              }
                          }
                        : undefined
                }
            >
                <div className="flex">
                    {/* Left Side: Status Stripe */}
                    {showStatus && <div className={`w-2 ${bgColor.replace('bg-', 'bg-opacity-100 bg-')}`}></div>}
                    
                    <div className="flex-grow flex flex-col">
                        {/* Top Section: Standard & Meta */}
                        <div className="px-6 py-4 flex flex-wrap items-center justify-between gap-2 border-b border-theme-subtle/30 bg-white/50">
                            <div className="flex items-center gap-3 min-w-0">
                                <span className="text-[10px] font-black text-theme-light uppercase tracking-widest truncate">
                                    {voucher.displayStandardName}
                                </span>
                                {voucher.isTestVoucher && (
                                    <span className="text-[9px] font-black bg-rose-500 text-white px-2 py-0.5 rounded-full uppercase tracking-tighter shrink-0">
                                        {t('voucher.testVoucher')}
                                    </span>
                                )}
                            </div>
                            <div className="flex flex-wrap items-center gap-2">
                                <VoucherProtectionBadge
                                    isTestVoucher={voucher.isTestVoucher}
                                    hasLayer2Anchor={voucher.hasLayer2Anchor}
                                    l2BackendKind={voucher.l2BackendKind}
                                    pastL2Retention={voucher.pastL2Retention}
                                    voucherStatus={statusName}
                                    hideWhenQuarantined
                                    size="sm"
                                    testId="voucher-card-l2-badge"
                                />
                                <TrustBadge trust={voucher.trust} size="sm" voucherStatus={statusName} />
                                {showStatus && !isArchivedView && (
                                    statusName === 'active' ? (
                                        <Advanced>
                                            <div className={`flex items-center gap-1.5 px-2 py-1 rounded-full text-[10px] font-black uppercase ${bgColor} ${color}`}>
                                                <StatusIcon size={12} />
                                                {getStatusLabel(statusName)}
                                            </div>
                                        </Advanced>
                                    ) : (
                                        <div className={`flex items-center gap-1.5 px-2 py-1 rounded-full text-[10px] font-black uppercase ${bgColor} ${color}`}>
                                            <StatusIcon size={12} />
                                            {getStatusLabel(statusName)}
                                        </div>
                                    )
                                )}
                                {isSelected && (
                                    <div className="text-theme-primary">
                                        <CheckCircle2 size={16} />
                                    </div>
                                )}
                                {mode === 'view' && onToggleExpand && (
                                    <button
                                        type="button"
                                        data-testid="voucher-card-expand-btn"
                                        aria-expanded={isExpanded}
                                        aria-label={t('common.toggleDetails', 'Details ein-/ausblenden')}
                                        onClick={(e) => {
                                            e.stopPropagation();
                                            onToggleExpand(voucher.localInstanceId);
                                        }}
                                        className="p-1.5 rounded-lg text-theme-light hover:text-theme-primary hover:bg-theme-primary/10 transition-colors"
                                    >
                                        <ChevronDown
                                            size={16}
                                            className={`transition-transform duration-200 ${isExpanded ? 'rotate-180' : ''}`}
                                        />
                                    </button>
                                )}
                            </div>
                        </div>

                        {/* Middle Section: Amount & Title */}
                        <div className="px-6 py-6 flex flex-col md:flex-row md:items-center justify-between gap-4">
                            <div>
                                {isArchivedView ? (
                                    <div className="space-y-0.5" data-testid="voucher-card-archived-summary">
                                        <h3 className="text-2xl font-black text-theme-light tracking-tight">
                                            {t('voucher.statusArchived')}
                                        </h3>
                                        <p className="text-xs font-bold text-theme-light/80">
                                            {t('voucher.remainingZero')}
                                        </p>
                                    </div>
                                ) : (
                                    <div className="flex items-baseline gap-2">
                                        <h3 className="text-3xl font-black text-theme-primary tracking-tighter">
                                            {formatAmount(displayAmount, precision)}
                                        </h3>
                                        <span className="text-lg font-bold text-theme-light uppercase">
                                            {formatUnit(voucher.displayCurrency, displayAmount, {
                                                standardUuid: voucher.voucherStandardUuid,
                                                isTestVoucher: voucher.isTestVoucher,
                                            })}
                                        </span>
                                    </div>
                                )}
                                <div className="flex items-center gap-2 mt-1">
                                    <UserAvatar
                                        size={18}
                                        name={`${voucher.creatorFirstName || ''} ${voucher.creatorLastName || ''}`.trim() || voucher.creatorId || voucher.localInstanceId}
                                    />
                                    <p className="text-xs font-bold text-theme-secondary flex items-center gap-2">
                                        {t('voucher.issuedBy')}{' '}
                                        <span className="text-theme-primary">{voucher.creatorFirstName} {voucher.creatorLastName}</span>
                                    </p>
                                </div>
                            </div>
                            
                            {!isExpanded && (
                                <div className="flex items-center justify-between md:justify-end gap-6">
                                    <div className="text-left md:text-right">
                                        <p className="text-[10px] font-black text-theme-light uppercase tracking-widest mb-1">{t('voucher.validUntilLabel')}</p>
                                        <p className="text-xs font-bold text-theme-secondary">{formatDate(voucher.validUntil)}</p>
                                    </div>
                                    {statusName === 'incomplete' && onRequestSignature && (
                                        <Button 
                                            size="xs" 
                                            variant="primary"
                                            onClick={(e) => {
                                                e.stopPropagation();
                                                onRequestSignature(voucher.localInstanceId, e);
                                            }}
                                        >
                                            {t('voucher.requestSignaturesBtn')}
                                        </Button>
                                    )}
                                    {mode === 'view' && !onToggleExpand && (
                                        onOpen ? (
                                            <button
                                                type="button"
                                                data-testid="voucher-card-open-btn"
                                                aria-label={t('voucher.fullDetailsView')}
                                                onClick={(e) => {
                                                    e.stopPropagation();
                                                    onOpen(voucher.localInstanceId);
                                                }}
                                                className="p-1.5 rounded-lg text-theme-light opacity-50 group-hover:opacity-100 group-hover:text-theme-primary hover:bg-theme-primary/10 transition-all cursor-pointer"
                                            >
                                                <ArrowUpRight size={20} />
                                            </button>
                                        ) : (
                                            <ArrowUpRight size={20} className="text-theme-light opacity-30 group-hover:opacity-100 group-hover:translate-x-1 group-hover:-translate-y-1 transition-all" />
                                        )
                                    )}
                                </div>
                            )}
                        </div>

                        {/* Adjustable Amount Section (SendView) */}
                        {mode === 'adjustable' && isSelected && voucher.allowPartialTransfers && (() => {
                            const maxPrecision = Math.min(
                                18,
                                Math.max(precision, getDecimalFractionLength(voucher.currentAmount, true)),
                            );
                            const formattedMax = formatAmount(voucher.currentAmount, maxPrecision);
                            const compareScale = Math.max(
                                getDecimalFractionLength(selectedAmount ?? '', false),
                                getDecimalFractionLength(voucher.currentAmount, false),
                            );
                            const selectedScaled = parseDecimalToScaledBigInt(selectedAmount ?? '', compareScale);
                            const maxScaled = parseDecimalToScaledBigInt(voucher.currentAmount, compareScale);
                            const isFullAmountSelected =
                                selectedScaled !== null && maxScaled !== null && selectedScaled === maxScaled;

                            return (
                                <div className="px-6 pb-6 animate-in fade-in slide-in-from-top-2" onClick={(e) => e.stopPropagation()}>
                                    <div className="pt-4 border-t border-theme-primary/10 flex flex-wrap items-center justify-between gap-2">
                                        <div className="flex flex-col">
                                            <span className="text-[9px] font-black text-theme-primary uppercase tracking-widest">
                                                {t('transfer.partialSend')}
                                            </span>
                                            <span
                                                data-testid="voucher-card-partial-max"
                                                className="text-[11px] font-medium text-theme-light"
                                            >
                                                {t('transfer.partialSendOfMax', {
                                                    max: formattedMax,
                                                    unit: formatUnit(voucher.displayCurrency, voucher.currentAmount, {
                                                        standardUuid: voucher.voucherStandardUuid,
                                                        isTestVoucher: voucher.isTestVoucher,
                                                    }),
                                                })}
                                            </span>
                                        </div>
                                        <div className="flex items-center gap-2">
                                            {!isFullAmountSelected && (
                                                <button
                                                    type="button"
                                                    data-testid="voucher-card-select-full-btn"
                                                    onClick={() => onAmountChange?.(voucher.localInstanceId, voucher.currentAmount, voucher.currentAmount)}
                                                    className="px-2.5 py-1.5 rounded-xl border border-theme-primary/30 bg-theme-primary/5 hover:bg-theme-primary/10 text-[11px] font-bold text-theme-primary transition-colors cursor-pointer whitespace-nowrap"
                                                >
                                                    {t('transfer.selectFullAmount', { max: formattedMax })}
                                                </button>
                                            )}
                                            <input 
                                                type="text"
                                                inputMode="decimal"
                                                value={selectedAmount} 
                                                onChange={(e) => onAmountChange?.(voucher.localInstanceId, e.target.value.replace(',', '.'), voucher.currentAmount)}
                                                className="w-24 py-1.5 px-3 text-right font-black text-xs rounded-xl border border-theme-primary/30 focus:outline-none focus:ring-2 focus:ring-theme-primary/20"
                                                aria-label={t('transfer.partialSend')}
                                            />
                                        </div>
                                    </div>
                                </div>
                            );
                        })()}

                        {/* Expanded Content (WalletView) */}
                        <div className={`transition-all duration-500 ease-in-out ${isExpanded ? 'max-h-[800px] opacity-100 pb-6 px-6' : 'max-h-0 opacity-0 overflow-hidden'}`}>
                            {children}
                        </div>
                    </div>
                </div>
                
                {/* Ticket Notch Decorations */}
                <div className="absolute top-1/2 -left-3 w-6 h-6 bg-bg-app rounded-full -translate-y-1/2 border-r border-theme-subtle/30 z-10 hidden md:block"></div>
                <div className="absolute top-1/2 -right-3 w-6 h-6 bg-bg-app rounded-full -translate-y-1/2 border-l border-theme-subtle/30 z-10 hidden md:block"></div>
            </Card>
        </div>
    );
});

VoucherCard.displayName = 'VoucherCard';
