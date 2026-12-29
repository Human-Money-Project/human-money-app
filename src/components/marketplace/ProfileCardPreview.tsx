// src/components/marketplace/ProfileCardPreview.tsx
import React from 'react';
import { useTranslation } from 'react-i18next';
import { Eye, Globe, Lock, Mail, MapPin, Phone, User } from 'lucide-react';
import { CardFieldVisibility, FrontendUserProfile, Skill } from '../../types';
import { normalizeCoordinates } from '../../utils/geoUtils';
import { findNearestOfflineCity } from '../../utils/offlineGeoMap';
import { SegmentedTabs } from '../ui/SegmentedTabs';
import { isSafeAvatarDataUri } from '../ui/UserAvatar';
import type { ReachHops } from '../settings/ReachChainSelector';

export interface ProfileCardPreviewProps {
    profile: FrontendUserProfile;
    visibility: CardFieldVisibility;
    skills: Skill[];
    published: boolean;
    maxHops: ReachHops;
    previewPerspective: 'contact' | 'forwarded';
    onPerspectiveChange: (perspective: 'contact' | 'forwarded') => void;
}

/**
 * Live audience-filtered preview of the edited business card.
 */
export const ProfileCardPreview: React.FC<ProfileCardPreviewProps> = ({
    profile,
    visibility,
    skills,
    published,
    maxHops,
    previewPerspective,
    onPerspectiveChange,
}) => {
    const { t } = useTranslation();

    const showPerspectiveTabs = published && maxHops >= 2;
    const effectivePerspective: 'contact' | 'forwarded' = showPerspectiveTabs
        ? previewPerspective
        : 'contact';

    const isVisibleInPreview = (key: keyof CardFieldVisibility): boolean => {
        if (!published) {
            return true;
        }
        const aud = visibility[key];
        if (aud === 'nobody') return false;
        if (effectivePerspective === 'forwarded' && aud === 'contacts') return false;
        return true;
    };

    const hiddenOverHopsLabels: string[] = [];
    if (showPerspectiveTabs && effectivePerspective === 'forwarded') {
        const hasStreet = Boolean(profile.address?.street?.trim() || profile.address?.houseNumber?.trim());
        const hasEmail = Boolean(profile.email?.trim());
        const hasPhone = Boolean(profile.phone?.trim());
        const hasOrg = Boolean(profile.organization?.trim());
        const hasCommunity = Boolean(profile.community?.trim());
        const hasUrl = Boolean(profile.url?.trim());
        const hasPicture = Boolean(profile.pictureUrl?.trim());
        const hasCity = Boolean(profile.address?.city?.trim() || profile.address?.zipCode?.trim());

        if (hasPhone && !isVisibleInPreview('phone')) {
            hiddenOverHopsLabels.push(t('profile.phone', 'Telefon'));
        }
        if (hasEmail && !isVisibleInPreview('email')) {
            hiddenOverHopsLabels.push(t('profile.email', 'E-Mail'));
        }
        if (hasStreet && !isVisibleInPreview('street')) {
            hiddenOverHopsLabels.push(t('profile.street', 'Straße'));
        }
        if (hasOrg && !isVisibleInPreview('organization')) {
            hiddenOverHopsLabels.push(t('profile.organization', 'Organisation'));
        }
        if (hasCommunity && !isVisibleInPreview('community')) {
            hiddenOverHopsLabels.push(t('profile.community', 'Gemeinschaft'));
        }
        if (hasUrl && !isVisibleInPreview('url')) {
            hiddenOverHopsLabels.push(t('profile.url', 'Webseite'));
        }
        if (hasPicture && !isVisibleInPreview('picture')) {
            hiddenOverHopsLabels.push(t('marketplace.avatarLabelShort', 'Profilbild'));
        }
        if (hasCity && !isVisibleInPreview('city')) {
            hiddenOverHopsLabels.push(t('profile.city', 'Ort'));
        }
    }

    const step1Name = t('settings.reachChainStep1Name', 'Hans');
    const step2Name = t('settings.reachChainStep2Name', 'Biene');

    const previewName = [
        isVisibleInPreview('name') ? profile.firstName : null,
        isVisibleInPreview('name') ? profile.lastName : null,
    ]
        .filter(Boolean)
        .join(' ');

    const safeAvatarUri =
        isVisibleInPreview('picture') && isSafeAvatarDataUri(profile.pictureUrl)
            ? profile.pictureUrl.trim()
            : undefined;
    const previewCoordCity = (() => {
        if (!isVisibleInPreview('coordinates') || !profile.coordinates?.trim()) return null;
        const normalized = normalizeCoordinates(profile.coordinates);
        if (!normalized) return null;
        const [latStr, lonStr] = normalized.split(',').map((s) => s.trim());
        const lat = parseFloat(latStr);
        const lon = parseFloat(lonStr);
        if (!Number.isFinite(lat) || !Number.isFinite(lon)) return null;
        const nearest = findNearestOfflineCity(lat, lon);
        return nearest && nearest.distanceKm <= 160 ? nearest.name : null;
    })();

    return (
        <div className="space-y-4">
            <div className="p-4 rounded-2xl bg-bg-app border border-theme-subtle space-y-3">
                <div className="flex items-center justify-between gap-2">
                    <h4 className="text-xs font-black uppercase tracking-wider text-theme-secondary flex items-center gap-1.5">
                        {published ? (
                            <Eye size={14} className="text-theme-primary shrink-0" />
                        ) : (
                            <Lock size={14} className="text-theme-light shrink-0" />
                        )}
                        <span>
                            {!published
                                ? t('marketplace.previewLocalTitle', 'Vorschau – nicht geteilt')
                                : maxHops === 1
                                  ? t('marketplace.previewDirectOnlyTitle', 'So sehen direkte Empfänger deine Karte')
                                  : t('marketplace.livePreviewTitle', 'So sehen andere deine Visitenkarte')}
                        </span>
                    </h4>
                </div>

                {!published && (
                    <p
                        data-testid="preview-local-only-banner"
                        className="text-[11px] text-theme-light leading-relaxed"
                    >
                        {t(
                            'marketplace.previewLocalOnlyBanner',
                            'Aktuell nur auf diesem Gerät gespeichert (z. B. als Vorlage für Gutscheine).',
                        )}
                    </p>
                )}

                {showPerspectiveTabs && (
                    <SegmentedTabs<'contact' | 'forwarded'>
                        fullWidth
                        className="!bg-bg-card-alternate !border-theme-light-border/40"
                        activeTab={effectivePerspective}
                        onChange={onPerspectiveChange}
                        tabs={[
                            {
                                id: 'contact',
                                label: t('marketplace.previewDirectTab', 'Direkt ({{step1}})', { step1: step1Name }),
                            },
                            {
                                id: 'forwarded',
                                label: t('marketplace.previewForwardedTab', 'Über Ecken (ab {{step2}})', { step2: step2Name }),
                            },
                        ]}
                    />
                )}
            </div>

            <div className="p-5 rounded-2xl bg-white border border-theme-subtle shadow-sm space-y-4">
                <div className="flex items-start gap-3">
                    <div className="w-12 h-12 rounded-2xl bg-theme-primary/10 text-theme-primary flex items-center justify-center font-bold text-base shrink-0 overflow-hidden">
                        {safeAvatarUri ? (
                            <img src={safeAvatarUri} alt="Avatar" className="w-full h-full object-cover" />
                        ) : (
                            previewName.charAt(0) || <User size={20} />
                        )}
                    </div>
                    <div className="min-w-0">
                        <h4 className="text-sm font-bold text-theme-secondary truncate">
                            {previewName || t('marketplace.previewNoName', 'Anonymer Kontakt')}
                        </h4>
                        {isVisibleInPreview('organization') && profile.organization && (
                            <p className="text-xs text-theme-light truncate">{profile.organization}</p>
                        )}
                        {isVisibleInPreview('community') && profile.community && (
                            <p className="text-[11px] text-theme-primary truncate font-medium">{profile.community}</p>
                        )}
                    </div>
                </div>

                <div className="space-y-1.5 text-xs text-theme-light pt-2 border-t border-theme-subtle/50">
                    {previewCoordCity && (
                        <div className="flex items-center gap-2 truncate" data-testid="profile-preview-geo">
                            <Globe size={13} className="shrink-0 text-theme-primary" />
                            <span className="truncate">
                                {t('profile.geo.cardPreviewArea', 'Ungefährer Standort: Raum {{city}}', {
                                    city: previewCoordCity,
                                })}
                            </span>
                        </div>
                    )}
                    {isVisibleInPreview('city') && profile.address?.city && (
                        <div className="flex items-center gap-2 truncate">
                            <MapPin size={13} className="shrink-0 text-theme-primary" />
                            <span>
                                {[profile.address?.zipCode, profile.address?.city].filter(Boolean).join(' ')}
                            </span>
                        </div>
                    )}
                    {isVisibleInPreview('street') && profile.address?.street && (
                        <div className="flex items-center gap-2 truncate">
                            <MapPin size={13} className="shrink-0 text-theme-light" />
                            <span>
                                {[profile.address?.street, profile.address?.houseNumber].filter(Boolean).join(' ')}
                            </span>
                        </div>
                    )}
                    {isVisibleInPreview('email') && profile.email && (
                        <div className="flex items-center gap-2 truncate">
                            <Mail size={13} className="shrink-0 text-theme-primary" />
                            <span>{profile.email}</span>
                        </div>
                    )}
                    {isVisibleInPreview('phone') && profile.phone && (
                        <div className="flex items-center gap-2 truncate">
                            <Phone size={13} className="shrink-0 text-theme-primary" />
                            <span>{profile.phone}</span>
                        </div>
                    )}
                    {isVisibleInPreview('url') && profile.url && (
                        <div className="flex items-center gap-2 truncate">
                            <Globe size={13} className="shrink-0 text-theme-primary" />
                            <span>{profile.url}</span>
                        </div>
                    )}
                </div>

                <div className="space-y-2 pt-2 border-t border-theme-subtle/50">
                    <h5 className="text-[11px] font-bold text-theme-secondary uppercase tracking-wider">
                        {t('marketplace.skillsHeader', 'Fähigkeiten')} ({skills.length})
                    </h5>
                    {skills.length === 0 ? (
                        <p className="text-xs text-theme-light italic">
                            {t('marketplace.noSkillsListed', 'Keine Fähigkeiten angegeben.')}
                        </p>
                    ) : (
                        <div className="space-y-1.5">
                            {skills.map((s, i) => (
                                <div key={i} className="p-2 rounded-xl bg-bg-app border border-theme-subtle/50 text-xs">
                                    <div className="font-bold text-theme-secondary flex items-center justify-between gap-1">
                                        <div className="flex items-center gap-1.5 min-w-0">
                                            <span className="truncate">{s.title || t('marketplace.untitled', 'Ohne Titel')}</span>
                                            {s.isRemote && (
                                                <span className="text-[9px] px-1 py-0.2 rounded font-semibold bg-sky-50 text-sky-700 border border-sky-200 shrink-0">
                                                    🌐 {t('marketplace.remoteBadgeShort', 'Online')}
                                                </span>
                                            )}
                                        </div>
                                        {s.pricing && (
                                            <span className="text-[10px] text-theme-primary font-semibold shrink-0">
                                                {s.pricing}
                                            </span>
                                        )}
                                    </div>
                                    {s.text && <p className="text-[11px] text-theme-light mt-0.5 leading-relaxed whitespace-pre-line break-words">{s.text}</p>}
                                </div>
                            ))}
                        </div>
                    )}
                </div>

                {hiddenOverHopsLabels.length > 0 && (
                    <div
                        data-testid="preview-hidden-fields-summary"
                        className="pt-2.5 border-t border-theme-subtle/50 flex items-start gap-1.5 text-[11px] text-theme-light leading-relaxed"
                    >
                        <Lock size={12} className="shrink-0 mt-0.5 text-slate-500" />
                        <span>
                            {t(
                                'marketplace.previewHiddenOverHopsSummary',
                                'Über Ecken ausgeblendet: {{fields}}.',
                                { fields: hiddenOverHopsLabels.join(', ') },
                            )}
                        </span>
                    </div>
                )}
            </div>
        </div>
    );
};
