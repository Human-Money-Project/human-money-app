// src/components/settings/CardVisibilityStatusRow.tsx
import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ArrowRight, Globe, Lock } from 'lucide-react';
import { CardFieldVisibility, FrontendMyMarketProfile } from '../../types';
import { marketService } from '../../services/marketService';
import { MY_PROFILE_UPDATED_EVENT, openOwnProfileEditor } from '../../utils/syncEvents';
import { detectCardPreset } from '../marketplace/useProfileCardEditor';
import { normalizeReachHops } from './ReachChainSelector';
import { Button } from '../ui/Button';
import type { TFunction } from 'i18next';

export function formatReachStepLabel(hops: number | undefined, t: TFunction): string {
    const normalized = normalizeReachHops(hops);
    if (normalized === 1) return t('settings.reachStep1Label', '1 · Direkt');
    if (normalized === 3) return t('settings.reachStep3Label', '3 · Weit');
    return t('settings.reachStep2Label', '2 · Mittel');
}

export function formatCardPresetShortLabel(
    visibility: CardFieldVisibility,
    t: TFunction,
): string {
    const preset = detectCardPreset(visibility);
    if (preset === 'local') {
        return t('marketplace.overHopsProtectContacts', 'Kontaktdaten schützen');
    }
    if (preset === 'business') {
        return t('marketplace.overHopsShowContact', 'Auch Tel & Mail zeigen');
    }
    if (preset === 'private') {
        return t('marketplace.overHopsNameCityOnly', 'Nur Name & Ort');
    }
    return t('marketplace.overHopsCustom', 'Eigene Auswahl');
}

export function formatCardSharingSummary(
    maxHops: number | undefined,
    visibility: CardFieldVisibility,
    t: TFunction,
): string {
    const normalized = normalizeReachHops(maxHops);
    const stepLabel = formatReachStepLabel(normalized, t);
    if (normalized === 1) {
        return t('marketplace.sharingSummaryDirect', 'Geteilt: {{step}}', { step: stepLabel });
    }
    const presetLabel = formatCardPresetShortLabel(visibility, t);
    return t('marketplace.sharingSummaryWithPreset', 'Geteilt: {{step}} · {{preset}}', {
        step: stepLabel,
        preset: presetLabel,
    });
}

export interface CardVisibilityStatusRowProps {
    myProfile?: FrontendMyMarketProfile | null;
    onEdit?: () => void;
    className?: string;
}

export function CardVisibilityStatusRow({
    myProfile: externalProfile,
    onEdit,
    className = '',
}: CardVisibilityStatusRowProps) {
    const { t } = useTranslation();
    const [internalProfile, setInternalProfile] = useState<FrontendMyMarketProfile | null>(null);
    const mountedRef = useRef(true);
    const seqRef = useRef(0);

    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
        };
    }, []);

    useEffect(() => {
        if (externalProfile !== undefined) return;
        const load = () => {
            if (typeof marketService?.getMyMarketProfile !== 'function') return;
            const seq = ++seqRef.current;
            marketService
                .getMyMarketProfile()
                .then((loaded) => {
                    if (mountedRef.current && seq === seqRef.current) {
                        setInternalProfile(loaded);
                    }
                })
                .catch(() => {
                    // Keep neutral local fallback if profile fetch is unavailable in tests/offline.
                });
        };
        load();

        const handleUpdated = (ev: Event) => {
            const custom = ev as CustomEvent<FrontendMyMarketProfile | undefined>;
            if (custom.detail?.profile) {
                seqRef.current += 1;
                setInternalProfile(custom.detail);
            } else {
                load();
            }
        };
        window.addEventListener(MY_PROFILE_UPDATED_EVENT, handleUpdated);
        return () => {
            window.removeEventListener(MY_PROFILE_UPDATED_EVENT, handleUpdated);
        };
    }, [externalProfile]);

    const profile = externalProfile !== undefined ? externalProfile : internalProfile;
    const isPublished = Boolean(profile?.published);

    const handleClick = () => {
        if (onEdit) {
            onEdit();
        } else {
            openOwnProfileEditor(isPublished ? { expandSharing: true } : undefined);
        }
    };

    const statusText =
        isPublished && profile
            ? formatCardSharingSummary(profile.maxHops, profile.visibility, t)
            : t(
                  'settings.cardStatusLocalOnly',
                  'Aktuell nur auf diesem Gerät gespeichert.',
              );

    return (
        <div
            data-testid="card-visibility-status-row"
            data-published={isPublished ? 'true' : 'false'}
            className={`flex flex-col sm:flex-row sm:items-center justify-between gap-3 p-3.5 rounded-2xl border ${
                isPublished
                    ? 'bg-theme-primary/5 border-theme-primary/25'
                    : 'bg-bg-app border-theme-subtle'
            } ${className}`}
        >
            <div className="flex items-start sm:items-center gap-2.5 min-w-0">
                <span
                    className={`mt-0.5 sm:mt-0 shrink-0 ${
                        isPublished ? 'text-theme-primary' : 'text-theme-light'
                    }`}
                >
                    {isPublished ? <Globe size={16} /> : <Lock size={16} />}
                </span>
                <div className="min-w-0">
                    <p className="text-xs font-bold text-theme-secondary">
                        {t('settings.cardStatusTitle', 'Meine Visitenkarte')}
                    </p>
                    <p
                        className="text-xs text-theme-light leading-relaxed"
                        data-testid="card-visibility-status-text"
                    >
                        {statusText}
                    </p>
                </div>
            </div>
            <Button
                type="button"
                size="xs"
                variant={isPublished ? 'outline' : 'primary'}
                onClick={handleClick}
                data-testid="card-visibility-status-action"
                className="self-start sm:self-auto shrink-0 flex items-center gap-1.5"
            >
                <span>
                    {isPublished
                        ? t('common.change', 'Ändern')
                        : t('settings.cardStatusSetupBtn', 'Einrichten')}
                </span>
                <ArrowRight size={12} />
            </Button>
        </div>
    );
}

export default CardVisibilityStatusRow;
