// src/components/settings/ReachChainSelector.tsx
import { useTranslation } from 'react-i18next';
import { ArrowRight } from 'lucide-react';
import { HelpIcon } from '../ui/HelpIcon';

export type ReachChainScope = 'marketplace' | 'wot';
export type ReachHops = 1 | 2 | 3;

export interface ReachChainSelectorProps {
    scope: ReachChainScope;
    value: ReachHops;
    onChange: (hops: ReachHops) => void;
    disabled?: boolean;
    compact?: boolean;
    showHeader?: boolean;
    headerTitle?: string;
    className?: string;
}

interface StepMeta {
    hops: ReachHops;
    testId: string;
    labelKey: string;
    labelFallback: string;
    tooltipKey: string;
    descKey: string;
}

function getStepMeta(scope: ReachChainScope): StepMeta[] {
    if (scope === 'marketplace') {
        return [
            {
                hops: 1,
                testId: 'preset-option-near',
                labelKey: 'settings.reachStep1Label',
                labelFallback: '1 · Direkt',
                tooltipKey: 'marketplace.reachStep1Tooltip',
                descKey: 'marketplace.reachStep1Desc',
            },
            {
                hops: 2,
                testId: 'preset-option-medium',
                labelKey: 'settings.reachStep2Label',
                labelFallback: '2 · Mittel',
                tooltipKey: 'marketplace.reachStep2Tooltip',
                descKey: 'marketplace.reachStep2Desc',
            },
            {
                hops: 3,
                testId: 'preset-option-far',
                labelKey: 'settings.reachStep3Label',
                labelFallback: '3 · Weit',
                tooltipKey: 'marketplace.reachStep3Tooltip',
                descKey: 'marketplace.reachStep3Desc',
            },
        ];
    }
    return [
        {
            hops: 1,
            testId: 'preset-option-near',
            labelKey: 'settings.reachStep1Label',
            labelFallback: '1 · Direkt',
            tooltipKey: 'contacts.reachStep1Tooltip',
            descKey: 'contacts.reachStep1Desc',
        },
        {
            hops: 2,
            testId: 'preset-option-medium',
            labelKey: 'settings.reachStep2Label',
            labelFallback: '2 · Mittel',
            tooltipKey: 'contacts.reachStep2Tooltip',
            descKey: 'contacts.reachStep2Desc',
        },
        {
            hops: 3,
            testId: 'preset-option-far',
            labelKey: 'settings.reachStep3Label',
            labelFallback: '3 · Weit',
            tooltipKey: 'contacts.reachStep3Tooltip',
            descKey: 'contacts.reachStep3Desc',
        },
    ];
}

export function normalizeReachHops(hops?: number | null): ReachHops {
    if (hops === 1) return 1;
    if (hops === 3) return 3;
    return 2;
}

export function ReachChainSelector({
    scope,
    value,
    onChange,
    disabled = false,
    compact = false,
    showHeader = true,
    headerTitle,
    className = '',
}: ReachChainSelectorProps) {
    const { t } = useTranslation();

    const activeValue = normalizeReachHops(value);
    const steps = getStepMeta(scope);
    const activeStep = steps.find((s) => s.hops === activeValue) ?? steps[1];

    const selfName = t('settings.reachChainSelf', 'Du');
    const step1Name = t('settings.reachChainStep1Name', 'Hans');
    const step2Name = t('settings.reachChainStep2Name', 'Biene');
    const step3Name = t('settings.reachChainStep3Name', 'Tom');

    const chainNodes = [
        { name: selfName, active: true, minHops: 0 },
        { name: step1Name, active: activeValue >= 1, minHops: 1 },
        { name: step2Name, active: activeValue >= 2, minHops: 2 },
        { name: step3Name, active: activeValue >= 3, minHops: 3 },
    ];

    const resolvedHeaderTitle =
        headerTitle ??
        (scope === 'marketplace'
            ? t('marketplace.reachChainQuestion', 'Wer sieht deine Karte?')
            : t('contacts.wotReachChainQuestion', 'Wie weit sollen deine Vertrauenseinstufungen geteilt werden?'));

    const interpolation = {
        self: selfName,
        step1: step1Name,
        step2: step2Name,
        step3: step3Name,
    };

    return (
        <div
            className={`space-y-2 ${className}`}
            data-testid={`reach-chain-${scope}`}
        >
            {showHeader && (
                <div className="flex items-center justify-between gap-2">
                    <span className="text-xs font-bold text-theme-secondary">
                        {resolvedHeaderTitle}
                    </span>
                    <HelpIcon topic="visibilityReach" size={14} />
                </div>
            )}

            {/* Illuminated visual hop chain: Du -> Hans -> Biene -> Tom */}
            <div
                className={`flex items-center justify-between gap-1 ${
                    compact ? 'px-2 py-1.5' : 'px-3 py-2'
                } rounded-xl bg-white border border-theme-subtle overflow-hidden`}
                aria-hidden="true"
                data-testid={`reach-chain-visual-${scope}`}
            >
                {chainNodes.map((node, idx) => (
                    <div key={idx} className="flex items-center gap-1 min-w-0 shrink">
                        {idx > 0 && (
                            <ArrowRight
                                size={compact ? 12 : 14}
                                className={`shrink-0 transition-colors ${
                                    node.active ? 'text-theme-primary' : 'text-theme-light/35'
                                }`}
                            />
                        )}
                        <span
                            data-active={node.active ? 'true' : 'false'}
                            className={`px-2 py-0.5 rounded-full text-[11px] leading-tight truncate transition-colors ${
                                node.active
                                    ? idx === 0
                                        ? 'bg-theme-secondary/10 text-theme-secondary font-bold'
                                        : 'bg-theme-primary/15 text-theme-primary font-bold border border-theme-primary/30'
                                    : 'bg-bg-app text-theme-light/60 font-medium border border-transparent'
                            }`}
                        >
                            {node.name}
                        </span>
                    </div>
                ))}
            </div>

            {/* 3 compact clickable hop buttons */}
            <div className="grid grid-cols-3 gap-2">
                {steps.map((step) => {
                    const isSelected = activeValue === step.hops;
                    const tooltipText = t(step.tooltipKey, interpolation);
                    return (
                        <button
                            key={step.hops}
                            type="button"
                            disabled={disabled}
                            onClick={() => {
                                if (!disabled && step.hops !== activeValue) {
                                    onChange(step.hops);
                                }
                            }}
                            aria-pressed={isSelected}
                            title={tooltipText}
                            data-testid={step.testId}
                            className={`px-2 ${
                                compact ? 'py-1.5 text-[11px]' : 'py-2 text-xs'
                            } rounded-xl border font-bold transition-all cursor-pointer disabled:opacity-50 truncate text-center ${
                                isSelected
                                    ? 'bg-theme-primary/10 border-theme-primary text-theme-primary shadow-xs ring-2 ring-theme-primary/20'
                                    : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/40 hover:bg-bg-app/60'
                            }`}
                        >
                            <span>{t(step.labelKey, step.labelFallback)}</span>
                        </button>
                    );
                })}
            </div>

            {/* Dynamic 1-line explanation for the selected hop & scope */}
            <p
                className="text-[11px] text-theme-light leading-relaxed"
                data-testid={`reach-chain-desc-${scope}`}
            >
                {t(activeStep.descKey, interpolation)}
            </p>
        </div>
    );
}

export default ReachChainSelector;
