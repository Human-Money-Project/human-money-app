// src/components/marketplace/PermanentOfferCard.tsx
import React, { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { ChevronRight, Globe, Infinity as InfinityIcon, MapPin, Tag } from 'lucide-react';
import type { ResolvedCreatorBalance } from '../../hooks/useCreatorBalances';
import { formatAdPricing } from '../../utils/adPricing';
import { getAdKindBadgeClass } from '../../utils/adEventFormat';
import type { PermanentOfferItem } from '../../utils/boardSkills';
import { CreatorBalanceBadge } from '../common/CreatorBalanceBadge';
import { TrustBadge } from '../ui/TrustBadge';
import { UserAvatar } from '../ui/UserAvatar';
import type { AdTrustDto } from './AdDetailModal';

export interface PermanentOfferCardProps {
    item: PermanentOfferItem;
    distanceKm?: number | null;
    creatorBalance?: ResolvedCreatorBalance | null;
    onOpenOwnProfile?: () => void;
    onOwnerClick?: (ownerDid: string) => void;
}

export const PermanentOfferCard: React.FC<PermanentOfferCardProps> = ({
    item,
    distanceKm,
    creatorBalance,
    onOpenOwnProfile,
    onOwnerClick,
}) => {
    const { t } = useTranslation();
    const { skill, isOwn, ownerDid, ownerName, ownerPictureUrl, ownerCity, trust } = item;

    const trimmedName = ownerName.trim();
    const displayName =
        trimmedName && !trimmedName.startsWith('did:key:') && !trimmedName.includes('@did:key:')
            ? trimmedName
            : t('marketplace.unknownPerson', 'Unbekannte Person');

    const trimmedCity = !skill.isRemote ? ownerCity?.trim() || '' : '';
    const formattedDistance =
        !skill.isRemote && distanceKm != null && Number.isFinite(distanceKm)
            ? distanceKm < 1
                ? '< 1 km'
                : `~${Math.round(distanceKm)} km`
            : '';
    const locationLabel =
        trimmedCity && formattedDistance
            ? `${trimmedCity} · ${formattedDistance}`
            : trimmedCity || formattedDistance;

    const trustDto = useMemo<AdTrustDto | null>(() => {
        if (!trust) return null;
        return {
            score: trust === 'trusted' ? 0.85 : 0,
            trustPercent: trust === 'trusted' ? 85 : 0,
            isOwnVoucher: false,
            blockedByOffender: false,
            additionalPathsCount: 0,
            viaGuarantor: false,
            bestPathNames: [],
        };
    }, [trust]);

    const hasActiveCreatorBalance = Boolean(!isOwn && creatorBalance && creatorBalance.activeCount > 0);
    const hasTagsRow = Boolean(skill.pricing || skill.isRemote || locationLabel || hasActiveCreatorBalance);

    const handleClick = () => {
        if (isOwn) {
            onOpenOwnProfile?.();
        } else {
            onOwnerClick?.(ownerDid);
        }
    };

    return (
        <button
            type="button"
            onClick={handleClick}
            data-testid={`permanent-offer-card-${item.id}`}
            className="w-full p-3 rounded-2xl bg-white border border-theme-subtle hover:border-theme-primary/40 hover:shadow-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-theme-primary/40 transition-all duration-150 shadow-xs cursor-pointer flex flex-col justify-between gap-2.5 text-left"
        >
            <div className="space-y-2 w-full">
                {/* Top meta row: Offer + Own badge on left, Permanent badge on right */}
                <div className="flex items-center justify-between gap-1.5 flex-wrap">
                    <div className="flex items-center gap-1 flex-wrap">
                        <span
                            className={`inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-bold uppercase tracking-wider ${getAdKindBadgeClass('offer')}`}
                            data-testid="permanent-offer-kind-badge"
                        >
                            {t('marketplace.adKindOffer', 'Angebot')}
                        </span>
                        {isOwn && (
                            <span
                                className="inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-bold bg-amber-50 text-amber-800 border border-amber-200"
                                data-testid="permanent-offer-own-badge"
                            >
                                {t('marketplace.myPermanentOfferBadge', 'Mein Angebot')}
                            </span>
                        )}
                    </div>

                    <span
                        className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full text-[10px] font-semibold bg-bg-app text-theme-light border border-theme-subtle"
                        data-testid="permanent-offer-badge"
                    >
                        <InfinityIcon size={10} className="text-theme-light shrink-0" aria-hidden="true" />
                        <span>{t('marketplace.permanentBadge', 'Dauerhaft')}</span>
                    </span>
                </div>

                {/* Title, optional description, compact tags */}
                <div className="min-w-0 space-y-1">
                    <h3 className="text-sm font-bold text-theme-secondary leading-snug line-clamp-2 break-words">
                        {skill.title}
                    </h3>

                    {skill.text && (
                        <p className="text-xs text-theme-light leading-snug line-clamp-2 break-words">
                            {skill.text}
                        </p>
                    )}

                    {hasTagsRow && (
                        <div className="flex flex-wrap items-center gap-1 pt-0.5">
                            {skill.pricing && (
                                <div className="inline-flex items-center gap-1 px-2 py-0.5 rounded-lg bg-theme-primary/5 text-theme-primary text-[11px] font-semibold border border-theme-primary/10">
                                    <Tag size={11} aria-hidden="true" />
                                    <span>{formatAdPricing(skill.pricing, t)}</span>
                                </div>
                            )}
                            {skill.isRemote ? (
                                <span
                                    className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-semibold bg-indigo-50 text-indigo-700 border border-indigo-200"
                                    data-testid="permanent-offer-remote-badge"
                                >
                                    <Globe size={10} aria-hidden="true" />
                                    <span>{t('marketplace.remoteBadge', 'Ortsunabhängig')}</span>
                                </span>
                            ) : locationLabel ? (
                                <span
                                    className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-medium bg-bg-app text-theme-light border border-theme-subtle"
                                    data-testid="permanent-offer-location-badge"
                                >
                                    <MapPin size={10} className="shrink-0" aria-hidden="true" />
                                    <span>{locationLabel}</span>
                                </span>
                            ) : null}
                            {!isOwn && <CreatorBalanceBadge balance={creatorBalance} compact />}
                        </div>
                    )}
                </div>
            </div>

            {/* Compact footer row: Avatar + Display name + compact Trust badge + chevron */}
            <div className="w-full pt-2 border-t border-theme-subtle/40 flex items-center justify-between gap-2">
                <div className="flex items-center gap-1.5 min-w-0">
                    <UserAvatar
                        size={20}
                        pictureUrl={ownerPictureUrl}
                        name={displayName}
                        rounded="full"
                    />
                    <span className="text-[11px] font-semibold text-theme-secondary truncate">
                        {displayName}
                    </span>
                    {!isOwn && <TrustBadge trust={trustDto} size="sm" binaryTrust compact />}
                </div>
                <ChevronRight size={14} className="text-theme-light shrink-0" aria-hidden="true" />
            </div>
        </button>
    );
};
