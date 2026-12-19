// src/components/marketplace/ProfileCardVisibilitySection.tsx
import React, { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ChevronDown, ChevronUp, Eye, EyeOff, Globe, Info, Lock, Users } from 'lucide-react';
import { CardFieldVisibility, FieldAudience } from '../../types';
import { settingsService } from '../../services/settingsService';
import { Advanced } from '../ui/Advanced';
import { HelpIcon } from '../ui/HelpIcon';
import { ReachChainSelector, ReachHops } from '../settings/ReachChainSelector';
import { formatCardSharingSummary } from '../settings/CardVisibilityStatusRow';
import { CardPresetId, detectCardPreset } from './useProfileCardEditor';

export interface VisibilityCycleButtonProps {
    field: keyof CardFieldVisibility;
    visibility: CardFieldVisibility;
    onCycle: (key: keyof CardFieldVisibility) => void;
}

const AUDIENCE_STYLE_MAP: Record<FieldAudience, string> = {
    everyone: 'bg-emerald-50 text-emerald-800 border-emerald-200 hover:bg-emerald-100',
    contacts: 'bg-sky-50 text-sky-800 border-sky-200 hover:bg-sky-100',
    nobody: 'bg-slate-100 text-slate-700 border-slate-200 hover:bg-slate-200',
};

/**
 * Expert-mode pill button cycling per-field audience visibility while keeping street clamped off 'everyone'.
 */
export const VisibilityCycleButton: React.FC<VisibilityCycleButtonProps> = ({
    field,
    visibility,
    onCycle,
}) => {
    const { t } = useTranslation();
    const current = visibility[field];

    const label =
        current === 'contacts'
            ? t('marketplace.visibilityDirect', 'Nur direkt')
            : current === 'nobody'
              ? t('marketplace.visibilityLocal', 'Lokal')
              : t('marketplace.visibilityEveryone', 'Alle');

    const icon =
        current === 'contacts' ? (
            <Users size={13} className="text-sky-600" />
        ) : current === 'nobody' ? (
            <EyeOff size={13} className="text-slate-500" />
        ) : (
            <Eye size={13} className="text-emerald-600" />
        );

    const titleText =
        field === 'street'
            ? t('marketplace.visibilityCycleStreetTooltip', 'Klicken zum Wechseln: Nur direkt (nicht weitergereicht) ➔ Lokal')
            : t('marketplace.visibilityCycleTooltip', 'Klicken zum Wechseln: Alle ➔ Nur direkt (nicht weitergereicht) ➔ Lokal');

    return (
        <Advanced>
            <button
                type="button"
                onClick={() => onCycle(field)}
                className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-[11px] font-semibold border transition-all cursor-pointer ${AUDIENCE_STYLE_MAP[current]}`}
                title={titleText}
                data-testid={`visibility-btn-${field}`}
            >
                {icon}
                <span>{label}</span>
            </button>
        </Advanced>
    );
};

export interface FieldVisibilityIndicatorProps {
    field: keyof CardFieldVisibility;
    visibility: CardFieldVisibility;
    published: boolean;
    maxHops: ReachHops;
    onCycle: (key: keyof CardFieldVisibility) => void;
}

/**
 * Shows clickable visibility chips in Expert Mode (only when published) and quiet
 * read-only protection badges on restricted fields in Simple Mode (only when published).
 */
export const FieldVisibilityIndicator: React.FC<FieldVisibilityIndicatorProps> = ({
    field,
    visibility,
    published,
    maxHops,
    onCycle,
}) => {
    const { t } = useTranslation();

    if (!published) {
        return null;
    }

    const audience = visibility[field];
    const simpleBadge =
        audience === 'nobody' ? (
            <span
                data-testid={`field-badge-${field}`}
                title={t('marketplace.fieldLocalTooltip', 'Wird nicht in deine Visitenkarte übernommen und bleibt auf diesem Gerät.')}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-medium bg-slate-100 text-slate-600 border border-slate-200 shrink-0"
            >
                <Lock size={10} className="shrink-0" />
                <span>{t('marketplace.fieldBadgeLocal', 'bleibt auf diesem Gerät')}</span>
            </span>
        ) : audience === 'contacts' && maxHops >= 2 ? (
            <span
                data-testid={`field-badge-${field}`}
                title={t(
                    'marketplace.fieldNotForwardedTooltip',
                    'Sichtbar für jeden, der deine Karte direkt von dir erhält (z. B. QR-Code, Link, Datei oder Zahlung) – wird beim Weiterreichen automatisch ausgeblendet.',
                )}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-medium bg-sky-50 text-sky-700 border border-sky-200 shrink-0"
            >
                <Lock size={10} className="shrink-0" />
                <span>{t('marketplace.fieldBadgeNotForwarded', 'nicht weitergereicht')}</span>
            </span>
        ) : null;

    return (
        <Advanced fallback={simpleBadge}>
            <VisibilityCycleButton
                field={field}
                visibility={visibility}
                onCycle={onCycle}
            />
        </Advanced>
    );
};

export interface ProfileCardVisibilitySectionProps {
    published: boolean;
    wasOriginallyPublished: boolean;
    activePublishedAdsCount?: number;
    maxHops: ReachHops;
    validityYears: number;
    visibility: CardFieldVisibility;
    initialExpandSharing?: boolean;
    onPublishedChange: (published: boolean) => void;
    onMaxHopsChange: (hops: ReachHops) => void;
    onValidityYearsChange: (years: number) => void;
    onApplyPreset: (presetId: CardPresetId) => void;
}

export const ProfileCardVisibilitySection: React.FC<ProfileCardVisibilitySectionProps> = ({
    published,
    wasOriginallyPublished,
    activePublishedAdsCount = 0,
    maxHops,
    validityYears,
    visibility,
    initialExpandSharing = false,
    onPublishedChange,
    onMaxHopsChange,
    onValidityYearsChange,
    onApplyPreset,
}) => {
    const { t } = useTranslation();
    const [isExpanded, setIsExpanded] = useState(() => Boolean(initialExpandSharing && published));
    const [wotHintKind, setWotHintKind] = useState<'none' | 'narrow' | 'sync_disabled'>('none');

    // Keep sharing options collapsed on reopen, but auto-expand when switching off -> on.
    const handleTogglePublished = (checked: boolean) => {
        if (checked && !published) {
            setIsExpanded(true);
        } else if (!checked) {
            setIsExpanded(false);
        }
        onPublishedChange(checked);
    };

    useEffect(() => {
        if (!published || maxHops !== 3 || !isExpanded) {
            setWotHintKind('none');
            return;
        }
        if (typeof settingsService?.getReachPreset !== 'function') {
            setWotHintKind('none');
            return;
        }
        let active = true;
        settingsService
            .getReachPreset()
            .then((dto) => {
                if (!active || !dto) return;
                if (!dto.wotShareViaSync) {
                    setWotHintKind('sync_disabled');
                } else if (dto.ownListMaxHops < 2) {
                    setWotHintKind('narrow');
                } else {
                    setWotHintKind('none');
                }
            })
            .catch(() => {
                if (active) setWotHintKind('none');
            });
        return () => {
            active = false;
        };
    }, [published, maxHops, isExpanded]);

    const currentPreset = detectCardPreset(visibility);
    const step2Name = t('settings.reachChainStep2Name', 'Biene');

    const summaryText = formatCardSharingSummary(maxHops, visibility, t);

    const overHopsOptions: { id: CardPresetId; label: string; recommended?: boolean; expertOnly?: boolean }[] = [
        {
            id: 'private',
            label: t('marketplace.overHopsNameCityOnly', 'Nur Name & Ort'),
            expertOnly: true,
        },
        {
            id: 'local',
            label: t('marketplace.overHopsProtectContacts', 'Kontaktdaten schützen'),
            recommended: true,
        },
        {
            id: 'business',
            label: t('marketplace.overHopsShowContact', 'Auch Tel & Mail zeigen'),
        },
    ];

    return (
        <div
            className={`rounded-2xl border transition-colors ${
                published
                    ? 'border-theme-primary/30 bg-theme-primary/5'
                    : 'border-theme-subtle bg-bg-app'
            }`}
            data-testid="card-visibility-section"
        >
            {/* Compact 1-line status bar */}
            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2.5 px-4 py-2.5">
                <div className="flex items-center gap-2.5 min-w-0 flex-1">
                    {published ? (
                        <Globe size={16} className="text-theme-primary shrink-0" />
                    ) : (
                        <Lock size={16} className="text-theme-light shrink-0" />
                    )}
                    <span
                        className="text-xs font-bold text-theme-secondary sm:truncate"
                        data-testid="card-sharing-summary-text"
                    >
                        {published
                            ? summaryText
                            : t('marketplace.cardLocalOnlyBarTitle', 'Bleibt nur auf diesem Gerät')}
                    </span>
                    <HelpIcon topic="cardVisibility" size={14} className="shrink-0" />
                </div>

                <div className="flex flex-wrap items-center gap-2 shrink-0">
                    <label className="inline-flex items-center gap-2 px-2.5 py-1 rounded-xl bg-white border border-theme-subtle text-[11px] font-bold text-theme-secondary cursor-pointer hover:border-theme-primary/40 transition-colors select-none">
                        <input
                            type="checkbox"
                            checked={published}
                            onChange={(e) => handleTogglePublished(e.target.checked)}
                            data-testid="editor-publish-checkbox"
                            className="w-3.5 h-3.5 rounded accent-theme-primary cursor-pointer shrink-0"
                        />
                        <span>{t('marketplace.shareCardToggleLabel', 'Visitenkarte teilen')}</span>
                    </label>

                    {published && (
                        <button
                            type="button"
                            onClick={() => setIsExpanded((prev) => !prev)}
                            data-testid="toggle-sharing-options-btn"
                            aria-expanded={isExpanded}
                            className="inline-flex items-center gap-1 px-2.5 py-1 rounded-xl bg-white border border-theme-subtle text-[11px] font-bold text-theme-primary hover:bg-theme-primary/5 hover:border-theme-primary/40 transition-colors cursor-pointer"
                        >
                            <span>
                                {isExpanded
                                    ? t('common.done', 'Fertig')
                                    : t('common.change', 'Ändern')}
                            </span>
                            {isExpanded ? <ChevronUp size={13} /> : <ChevronDown size={13} />}
                        </button>
                    )}
                </div>
            </div>

            {/* Honest unpublish notice when switching an already-published card off */}
            {!published && wasOriginallyPublished && (
                <div
                    data-testid="unpublish-honest-notice"
                    className="mx-3 mb-3 px-3 py-2.5 rounded-xl bg-amber-50 border border-amber-200 text-amber-950 text-[11px] leading-relaxed flex items-start gap-2"
                >
                    <Info size={14} className="shrink-0 mt-0.5 text-amber-600" />
                    <div className="space-y-1">
                        <p>
                            {t(
                                'marketplace.unpublishHonestNotice',
                                'Wird nicht mehr geteilt. Über Online-Postfächer wird deine Karte zurückgezogen; reine Offline-Kopien laufen erst nach Ablauf ihrer Gültigkeit ab.',
                            )}
                        </p>
                        {activePublishedAdsCount > 0 && (
                            <p
                                className="font-semibold"
                                data-testid="unpublish-active-ads-warning"
                            >
                                {t(
                                    'marketplace.unpublishActiveAdsWarning',
                                    'Hinweis: Deine {{count}} aktiven Inserate sind damit ebenfalls nicht mehr für andere sichtbar.',
                                    { count: activePublishedAdsCount },
                                )}
                            </p>
                        )}
                    </div>
                </div>
            )}

            {/* Collapsible sharing controls (shown only when published && expanded) */}
            {published && isExpanded && (
                <div
                    className="px-4 pb-4 pt-3 border-t border-theme-primary/15 space-y-4"
                    data-testid="card-sharing-options-panel"
                >
                    {/* Row 1: Interactive chain selector */}
                    <ReachChainSelector
                        scope="marketplace"
                        value={maxHops}
                        onChange={onMaxHopsChange}
                        compact
                    />

                    {maxHops === 3 && wotHintKind !== 'none' && (
                        <div
                            data-testid="editor-reach-wot-hint"
                            className="px-3 py-2 rounded-xl bg-white/80 border border-theme-subtle text-[11px] text-theme-secondary flex items-start gap-2 leading-relaxed"
                        >
                            <Info size={13} className="shrink-0 mt-0.5 text-theme-primary" />
                            <span>
                                {wotHintKind === 'sync_disabled'
                                    ? t('marketplace.reachWotSyncDisabledHint')
                                    : t('marketplace.reachWotNarrowHint')}
                            </span>
                        </div>
                    )}

                    {/* Row 2: Over-hops visibility (ONLY when hop 2 or 3 is selected) */}
                    {maxHops >= 2 && (
                        <div className="space-y-2 pt-3 border-t border-theme-primary/10" data-testid="over-hops-visibility-row">
                            <div className="flex items-center justify-between gap-2">
                                <span className="text-xs font-bold text-theme-secondary">
                                    {t(
                                        'marketplace.overHopsQuestion',
                                        'Was sehen Leute über Ecken (ab {{step2}})?',
                                        { step2: step2Name },
                                    )}
                                </span>
                                <HelpIcon topic="cardVisibility" size={14} />
                            </div>

                            <div className="flex flex-wrap items-center gap-2">
                                {overHopsOptions.map((opt) => {
                                    const isSelected = currentPreset === opt.id;
                                    const button = (
                                        <button
                                            key={opt.id}
                                            type="button"
                                            onClick={() => onApplyPreset(opt.id)}
                                            aria-pressed={isSelected}
                                            data-testid={`preset-option-${opt.id}`}
                                            className={`inline-flex items-center gap-1.5 px-3 py-1.5 rounded-xl text-xs font-bold border transition-all cursor-pointer ${
                                                isSelected
                                                    ? 'bg-theme-primary/10 border-theme-primary text-theme-primary shadow-xs ring-2 ring-theme-primary/20'
                                                    : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/40 hover:bg-bg-app/60'
                                            }`}
                                        >
                                            <span>{opt.label}</span>
                                            {opt.recommended && (
                                                <span className="px-1.5 py-0.5 rounded-full text-[9px] font-bold bg-emerald-500/10 text-emerald-700 border border-emerald-500/20">
                                                    {t('common.recommended', 'Empfohlen')}
                                                </span>
                                            )}
                                        </button>
                                    );
                                    if (opt.expertOnly) {
                                        return (
                                            <Advanced key={opt.id}>
                                                {button}
                                            </Advanced>
                                        );
                                    }
                                    return button;
                                })}

                                <Advanced
                                    fallback={
                                        currentPreset === 'private' || currentPreset === 'custom' ? (
                                            <span
                                                data-testid="over-hops-active-custom-chip"
                                                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-xl text-[11px] font-semibold bg-white border border-theme-subtle text-theme-secondary"
                                            >
                                                <span>
                                                    {currentPreset === 'private'
                                                        ? t('marketplace.overHopsNameCityOnly', 'Nur Name & Ort')
                                                        : t('marketplace.overHopsCustom', 'Eigene Auswahl')}
                                                </span>
                                            </span>
                                        ) : null
                                    }
                                >
                                    {currentPreset === 'custom' && (
                                        <span
                                            data-testid="over-hops-custom-badge"
                                            className="inline-flex items-center gap-1 px-2.5 py-1 rounded-xl text-[11px] font-semibold bg-theme-primary/10 border border-theme-primary/30 text-theme-primary"
                                        >
                                            {t('marketplace.overHopsCustom', 'Eigene Auswahl')}
                                        </span>
                                    )}
                                </Advanced>
                            </div>
                        </div>
                    )}

                    {/* Expert-only card validity setting */}
                    <Advanced>
                        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2 pt-3 border-t border-theme-primary/10">
                            <label
                                htmlFor="editorValidityYearsSelect"
                                className="text-xs font-bold text-theme-secondary"
                            >
                                {t('marketplace.validityYearsLabel', 'Gültigkeit der Visitenkarte')}
                            </label>
                            <select
                                id="editorValidityYearsSelect"
                                data-testid="editor-validity-years-select"
                                value={validityYears}
                                onChange={(e) => onValidityYearsChange(Number(e.target.value))}
                                className="px-3 py-1.5 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary shrink-0 focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer"
                            >
                                <option value={1}>{t('marketplace.validityYears1', '1 Jahr')}</option>
                                <option value={2}>{t('marketplace.validityYears2', '2 Jahre (Standard)')}</option>
                                <option value={3}>{t('marketplace.validityYears3', '3 Jahre')}</option>
                            </select>
                        </div>
                    </Advanced>
                </div>
            )}
        </div>
    );
};
