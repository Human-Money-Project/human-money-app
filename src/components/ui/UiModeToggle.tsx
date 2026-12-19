// src/components/ui/UiModeToggle.tsx
import React from 'react';
import { useTranslation } from 'react-i18next';
import { SlidersHorizontal, Sparkles, Wrench } from 'lucide-react';
import { useUiMode } from '../../context/UiModeContext';

export interface UiModeToggleProps {
    variant?: 'compact' | 'full' | 'bar';
    className?: string;
}

/**
 * Switches between Simple ("Einfach") and Expert ("Erweitert") UI modes.
 */
export const UiModeToggle: React.FC<UiModeToggleProps> = ({
    variant = 'compact',
    className = '',
}) => {
    const { t } = useTranslation();
    const { mode, setMode } = useUiMode();

    if (variant === 'full') {
        return (
            <div
                className={`grid grid-cols-1 sm:grid-cols-2 gap-3 ${className}`}
                data-testid="ui-mode-toggle-full"
                role="group"
                aria-label={t('settings.viewModeTitle')}
            >
                <button
                    type="button"
                    onClick={() => setMode('simple')}
                    aria-pressed={mode === 'simple'}
                    data-testid="ui-mode-card-simple"
                    className={`text-left p-4 rounded-2xl border transition-all cursor-pointer flex items-start gap-3 ${
                        mode === 'simple'
                            ? 'bg-theme-primary/10 border-theme-primary ring-2 ring-theme-primary/20 shadow-sm'
                            : 'bg-white border-theme-subtle hover:border-theme-primary/40'
                    }`}
                >
                    <Sparkles
                        size={18}
                        className={`shrink-0 mt-0.5 ${
                            mode === 'simple' ? 'text-theme-primary' : 'text-theme-light'
                        }`}
                    />
                    <div className="min-w-0">
                        <div className="font-bold text-sm text-theme-secondary">
                            {t('common.uiModeSimple')}
                        </div>
                        <p className="text-xs text-theme-light mt-1 leading-relaxed">
                            {t('common.uiModeSimpleDesc')}
                        </p>
                    </div>
                </button>

                <button
                    type="button"
                    onClick={() => setMode('expert')}
                    aria-pressed={mode === 'expert'}
                    data-testid="ui-mode-card-expert"
                    className={`text-left p-4 rounded-2xl border transition-all cursor-pointer flex items-start gap-3 ${
                        mode === 'expert'
                            ? 'bg-theme-primary/10 border-theme-primary ring-2 ring-theme-primary/20 shadow-sm'
                            : 'bg-white border-theme-subtle hover:border-theme-primary/40'
                    }`}
                >
                    <Wrench
                        size={18}
                        className={`shrink-0 mt-0.5 ${
                            mode === 'expert' ? 'text-theme-primary' : 'text-theme-light'
                        }`}
                    />
                    <div className="min-w-0">
                        <div className="font-bold text-sm text-theme-secondary">
                            {t('common.uiModeExpert')}
                        </div>
                        <p className="text-xs text-theme-light mt-1 leading-relaxed">
                            {t('common.uiModeExpertDesc')}
                        </p>
                    </div>
                </button>
            </div>
        );
    }

    if (variant === 'bar') {
        return (
            <div
                className={`space-y-1.5 ${className}`.trim()}
                data-testid="ui-mode-toggle-bar"
                role="group"
                aria-label={t('settings.viewModeTitle')}
            >
                <div className="flex items-center justify-between gap-2 flex-wrap">
                    <div className="flex items-center gap-2 min-w-0">
                        <SlidersHorizontal size={16} className="text-theme-primary shrink-0" aria-hidden="true" />
                        <span className="text-xs font-bold text-theme-secondary">
                            {t('settings.viewModeTitle')}
                        </span>
                    </div>
                    <div className="inline-flex items-center p-0.5 rounded-xl bg-theme-subtle/30 border border-theme-subtle/60 shrink-0">
                        <button
                            type="button"
                            onClick={() => setMode('simple')}
                            aria-pressed={mode === 'simple'}
                            data-testid="ui-mode-bar-simple"
                            className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-bold transition-all cursor-pointer ${
                                mode === 'simple'
                                    ? 'bg-white text-theme-primary shadow-sm ring-1 ring-theme-primary/20'
                                    : 'text-theme-light hover:text-theme-secondary'
                            }`}
                        >
                            <Sparkles size={13} aria-hidden="true" />
                            <span>{t('common.uiModeSimple')}</span>
                        </button>
                        <button
                            type="button"
                            onClick={() => setMode('expert')}
                            aria-pressed={mode === 'expert'}
                            data-testid="ui-mode-bar-expert"
                            className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-bold transition-all cursor-pointer ${
                                mode === 'expert'
                                    ? 'bg-white text-theme-primary shadow-sm ring-1 ring-theme-primary/20'
                                    : 'text-theme-light hover:text-theme-secondary'
                            }`}
                        >
                            <Wrench size={13} aria-hidden="true" />
                            <span>{t('common.uiModeExpert')}</span>
                        </button>
                    </div>
                </div>
                <p
                    className="text-[11px] text-theme-light leading-snug"
                    data-testid="ui-mode-bar-desc"
                >
                    {mode === 'simple'
                        ? t('common.uiModeSimpleDesc')
                        : t('common.uiModeExpertDesc')}
                </p>
            </div>
        );
    }

    const simpleTitle = `${t('common.uiModeSimple')}: ${t('common.uiModeSimpleDesc')}`;
    const expertTitle = `${t('common.uiModeExpert')}: ${t('common.uiModeExpertDesc')}`;

    return (
        <div
            className={`inline-flex items-center p-0.5 rounded-xl bg-theme-subtle/30 border border-theme-subtle/60 shrink-0 ${className}`}
            data-testid="ui-mode-toggle"
            role="group"
            aria-label={t('settings.viewModeTitle')}
        >
            <button
                type="button"
                onClick={() => setMode('simple')}
                aria-pressed={mode === 'simple'}
                aria-label={t('common.uiModeSimple')}
                title={simpleTitle}
                data-testid="ui-mode-simple"
                className={`p-1.5 rounded-lg transition-all cursor-pointer ${
                    mode === 'simple'
                        ? 'bg-white text-theme-primary shadow-sm ring-1 ring-theme-primary/20'
                        : 'text-theme-light hover:text-theme-secondary'
                }`}
            >
                <Sparkles size={14} aria-hidden="true" />
            </button>
            <button
                type="button"
                onClick={() => setMode('expert')}
                aria-pressed={mode === 'expert'}
                aria-label={t('common.uiModeExpert')}
                title={expertTitle}
                data-testid="ui-mode-expert"
                className={`p-1.5 rounded-lg transition-all cursor-pointer ${
                    mode === 'expert'
                        ? 'bg-white text-theme-primary shadow-sm ring-1 ring-theme-primary/20'
                        : 'text-theme-light hover:text-theme-secondary'
                }`}
            >
                <Wrench size={14} aria-hidden="true" />
            </button>
        </div>
    );
};
