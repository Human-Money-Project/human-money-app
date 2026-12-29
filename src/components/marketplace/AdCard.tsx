// src/components/marketplace/AdCard.tsx
import React, { useState, useMemo, useCallback } from 'react';
import { useTranslation } from 'react-i18next';
import {
    Calendar,
    ChevronRight,
    Clock,
    Globe,
    Image as ImageIcon,
    ImageOff,
    MapPin,
    Tag,
} from 'lucide-react';
import { UserAvatar } from '../ui/UserAvatar';
import { AD_CATEGORY_LABEL_KEYS, Ad, FrontendEntrySource, FrontendTrustTier, VoucherTrustDto } from '../../types';
import { TrustBadge } from '../ui/TrustBadge';
import { formatEventDateTime, getAdKindBadgeClass, resolveAdPlace } from '../../utils/adEventFormat';
import { formatAdPricing } from '../../utils/adPricing';
import { resolveMarketTrustDto } from '../../utils/trustPresentation';
import type { ResolvedCreatorBalance } from '../../hooks/useCreatorBalances';
import { CreatorBalanceBadge } from '../common/CreatorBalanceBadge';
import { AdDetailModal } from './AdDetailModal';
import { clearAdImageCache, useAdImage } from './useAdImage';

export { clearAdImageCache };

export function resolveAuthorHops(sources?: FrontendEntrySource[]): number {
    if (!sources || sources.length === 0) return 99;
    return Math.min(
        ...sources.map((s) => (s.kind === 'card' ? s.hops : 1))
    );
}

export interface AdCardProps {
    ad: Ad;
    ownerDid: string;
    ownerName: string;
    ownerPictureUrl?: string | null;
    trust?: FrontendTrustTier;
    wotTrust?: VoucherTrustDto | null;
    daysLeft?: number;
    allowInquiries?: boolean;
    isOwn?: boolean;
    isNew?: boolean;
    mediaAutoLoadMaxHops?: number;
    wifiOnly?: boolean;
    authorHops?: number;
    ownerCity?: string | null;
    distanceKm?: number | null;
    creatorBalance?: ResolvedCreatorBalance | null;
    onEditOwnAd?: (ad: Ad) => void;
    onOpenDetail?: (ad: Ad) => void;
    onInquire?: (ad: Ad, ownerDid: string, ownerName: string) => void;
    onPay?: (ownerDid: string) => void;
    onOwnerClick?: (ownerDid: string, isOwn?: boolean) => void;
}

export const AdCard: React.FC<AdCardProps> = ({
    ad,
    ownerDid,
    ownerName,
    ownerPictureUrl,
    trust,
    wotTrust,
    daysLeft,
    allowInquiries,
    isOwn,
    isNew,
    mediaAutoLoadMaxHops = 2,
    wifiOnly = false,
    authorHops,
    ownerCity,
    distanceKm,
    creatorBalance,
    onEditOwnAd,
    onOpenDetail,
    onInquire,
    onPay,
    onOwnerClick,
}) => {
    const { t, i18n } = useTranslation();
    const [isDetailOpen, setIsDetailOpen] = useState(false);

    const imageToken = ad.imageToken;
    const {
        imageUri,
        imageFailed,
        isImageLoading,
        shouldAutoLoad,
        isWifiBlocked,
        manualLoadRequested,
        requestManualLoad,
        markImageFailed,
    } = useAdImage({
        ownerDid,
        imageToken,
        isOwn,
        authorHops,
        mediaAutoLoadMaxHops,
        wifiOnly,
    });

    const nowSecs = Math.floor(Date.now() / 1000);
    const effectiveDaysLeft =
        daysLeft !== undefined
            ? daysLeft
            : ad.expiresAt > nowSecs
            ? Math.ceil((ad.expiresAt - nowSecs) / 86400)
            : 0;

    const isEvent = ad.kind === 'event';
    const isExpiringSoon = !isEvent && effectiveDaysLeft <= 14;
    const kindLabel =
        ad.kind === 'offer'
            ? t('marketplace.adKindOffer', 'Angebot')
            : ad.kind === 'request'
                ? t('marketplace.adKindRequest', 'Gesuch')
                : t('marketplace.adKindEvent', 'Termin');

    const trimmedName = ownerName.trim();
    const displayName =
        trimmedName && !trimmedName.startsWith('did:key:') && !trimmedName.includes('@did:key:')
            ? trimmedName
            : t('marketplace.unknownPerson', 'Unbekannte Person');

    const resolvedPlace = resolveAdPlace(ad, ownerCity);
    const trimmedCity = resolvedPlace.label;
    const formattedDistance =
        !ad.isRemote &&
        (!isEvent || Boolean(ad.eventCoordinates)) &&
        distanceKm != null &&
        Number.isFinite(distanceKm)
            ? distanceKm < 1
                ? '< 1 km'
                : `~${Math.round(distanceKm)} km`
            : '';
    const locationLabel =
        trimmedCity && formattedDistance
            ? `${trimmedCity} · ${formattedDistance}`
            : trimmedCity || formattedDistance;

    const trustDto = useMemo(
        () => resolveMarketTrustDto(wotTrust, trust),
        [wotTrust, trust],
    );

    const hasActiveCreatorBalance = Boolean(!isOwn && creatorBalance && creatorBalance.activeCount > 0);
    const hasTagsRow = Boolean(
        ad.pricing || ad.isRemote || locationLabel || hasActiveCreatorBalance,
    );

    const handleCloseDetail = useCallback(() => setIsDetailOpen(false), []);

    const openDetail = useCallback(() => {
        setIsDetailOpen(true);
        onOpenDetail?.(ad);
    }, [ad, onOpenDetail]);

    const handleCardKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
        if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            openDetail();
        }
    };

    return (
        <>
            <div
                role="button"
                tabIndex={0}
                aria-haspopup="dialog"
                onClick={openDetail}
                onKeyDown={handleCardKeyDown}
                className="p-3 rounded-2xl bg-white border border-theme-subtle hover:border-theme-primary/40 hover:shadow-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-theme-primary/40 transition-all duration-150 shadow-xs cursor-pointer flex flex-col justify-between gap-2.5 text-left"
                data-testid={`ad-card-${ad.id}`}
            >
                <div className="space-y-2">
                    {/* Top meta row: Kind + Category + Own badges on left, Event date or Days left on right */}
                    <div className="flex items-center justify-between gap-1.5 flex-wrap">
                        <div className="flex items-center gap-1 flex-wrap">
                            <span
                                className={`inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-bold uppercase tracking-wider ${getAdKindBadgeClass(ad.kind)}`}
                                data-testid="ad-kind-badge"
                            >
                                {kindLabel}
                            </span>
                            {ad.category && ad.category !== 'other' && (
                                <span
                                    className="inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-semibold bg-bg-app text-theme-secondary border border-theme-subtle"
                                    data-testid="ad-category-badge"
                                >
                                    {t(AD_CATEGORY_LABEL_KEYS[ad.category])}
                                </span>
                            )}
                            {isOwn && (
                                <span
                                    className="inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-bold bg-amber-50 text-amber-800 border border-amber-200"
                                    data-testid="ad-own-badge"
                                >
                                    {t('marketplace.myAdBadge', 'Mein Inserat')}
                                </span>
                            )}
                            {isNew && (
                                <span
                                    className="inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-bold bg-theme-primary text-white"
                                    data-testid="ad-new-badge"
                                >
                                    {t('common.newBadge', 'Neu')}
                                </span>
                            )}
                        </div>

                        {isEvent && ad.eventAt ? (
                            <span
                                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-semibold bg-violet-50 text-violet-800 border border-violet-200"
                                data-testid="ad-event-date-badge"
                            >
                                <Calendar size={11} className="text-violet-600 shrink-0" />
                                <span>{formatEventDateTime(ad.eventAt, ad.eventAllDay, i18n.language)}</span>
                            </span>
                        ) : (
                            <span
                                className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full text-[10px] font-semibold ${
                                    isExpiringSoon
                                        ? 'bg-amber-50 text-amber-800 border border-amber-200'
                                        : 'bg-bg-app text-theme-light border border-theme-subtle'
                                }`}
                                title={t('marketplace.daysLeftTooltip', 'Gültig bis {{date}} (noch {{days}} Tage)', {
                                    date: new Date(ad.expiresAt * 1000).toLocaleDateString(),
                                    days: effectiveDaysLeft,
                                })}
                            >
                                <Clock size={10} className={isExpiringSoon ? 'text-amber-600' : 'text-theme-light'} />
                                <span>
                                    {effectiveDaysLeft === 1
                                        ? t('marketplace.oneDayLeft', 'noch 1 Tag')
                                        : t('marketplace.daysLeft', 'noch {{count}} Tage', { count: effectiveDaysLeft })}
                                </span>
                            </span>
                        )}
                    </div>

                    {/* Middle preview row: Title + concise text + tags on left, compact square thumbnail on right */}
                    <div className="flex items-start justify-between gap-2.5 min-w-0">
                        <div className="min-w-0 flex-1 space-y-1">
                            <h3 className="text-sm font-bold text-theme-secondary leading-snug line-clamp-2 break-words">
                                {ad.title}
                            </h3>

                            {ad.text && (
                                <p className="text-xs text-theme-light leading-snug line-clamp-2 break-words">
                                    {ad.text}
                                </p>
                            )}

                            {hasTagsRow && (
                                <div className="flex flex-wrap items-center gap-1 pt-0.5">
                                    {ad.pricing && (
                                        <div className="inline-flex items-center gap-1 px-2 py-0.5 rounded-lg bg-theme-primary/5 text-theme-primary text-[11px] font-semibold border border-theme-primary/10">
                                            <Tag size={11} />
                                            <span>{formatAdPricing(ad.pricing, t)}</span>
                                        </div>
                                    )}
                                    {ad.isRemote ? (
                                        <span
                                            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-semibold bg-indigo-50 text-indigo-700 border border-indigo-200"
                                            data-testid="ad-remote-badge"
                                        >
                                            <Globe size={10} />
                                            <span>{t('marketplace.remoteBadge', 'Ortsunabhängig')}</span>
                                        </span>
                                    ) : locationLabel ? (
                                        <span
                                            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-medium bg-bg-app text-theme-light border border-theme-subtle max-w-full"
                                            data-testid="ad-location-badge"
                                            title={locationLabel}
                                        >
                                            <MapPin size={10} className="shrink-0" />
                                            <span className="truncate">{locationLabel}</span>
                                        </span>
                                    ) : null}
                                    {!isOwn && <CreatorBalanceBadge balance={creatorBalance} compact />}
                                </div>
                            )}
                        </div>

                        {imageToken && (
                            <div className="relative shrink-0">
                                {imageUri && !imageFailed ? (
                                    <img
                                        src={imageUri}
                                        alt={ad.title}
                                        data-testid="ad-card-image"
                                        className="w-16 h-16 sm:w-[72px] sm:h-[72px] object-cover rounded-xl border border-theme-subtle/50"
                                        onError={markImageFailed}
                                    />
                                ) : imageFailed ? (
                                    <div
                                        data-testid="ad-card-image-unavailable"
                                        title={t('marketplace.imageUnavailable', 'Bild nicht mehr verfügbar')}
                                        aria-label={t('marketplace.imageUnavailable', 'Bild nicht mehr verfügbar')}
                                        className="w-16 h-16 sm:w-[72px] sm:h-[72px] rounded-xl bg-bg-app border border-theme-subtle/60 text-theme-light/70 flex items-center justify-center"
                                    >
                                        <ImageOff size={18} />
                                    </div>
                                ) : !shouldAutoLoad && !manualLoadRequested ? (
                                    <div
                                        data-testid="ad-card-image-placeholder"
                                        title={
                                            isWifiBlocked
                                                ? t('marketplace.imageWifiOnlyHint')
                                                : t('marketplace.imageDeferredHint')
                                        }
                                        aria-label={
                                            isWifiBlocked
                                                ? t('marketplace.imageWifiOnlyHint')
                                                : t('marketplace.imageDeferredHint')
                                        }
                                        className="w-16 h-16 sm:w-[72px] sm:h-[72px] rounded-xl bg-bg-app border border-theme-subtle text-theme-primary/70 flex items-center justify-center"
                                    >
                                        <ImageIcon size={18} />
                                    </div>
                                ) : isImageLoading ? (
                                    <div
                                        className="w-16 h-16 sm:w-[72px] sm:h-[72px] rounded-xl bg-bg-app border border-theme-subtle/50 animate-pulse"
                                        aria-hidden="true"
                                    />
                                ) : null}
                                {ad.extraImageTokens && ad.extraImageTokens.length > 0 && (
                                    <span
                                        data-testid="ad-card-extra-images-badge"
                                        className="absolute bottom-1 right-1 px-1.5 py-0.5 rounded-md bg-black/65 text-white text-[10px] font-bold leading-none"
                                    >
                                        +{ad.extraImageTokens.length}
                                    </span>
                                )}
                            </div>
                        )}
                    </div>
                </div>

                {/* Compact footer row: Avatar + Display name + Trust badge + Detail affordance */}
                <div className="pt-2 border-t border-theme-subtle/40 flex items-center justify-between gap-2">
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
                        {!isOwn && <TrustBadge trust={trustDto} size="sm" interactive={false} compact />}
                    </div>
                    <ChevronRight size={14} className="text-theme-light shrink-0" aria-hidden="true" />
                </div>
            </div>

            {isDetailOpen && (
                <AdDetailModal
                    isOpen={isDetailOpen}
                    onClose={handleCloseDetail}
                    ad={ad}
                    ownerDid={ownerDid}
                    displayName={displayName}
                    ownerPictureUrl={ownerPictureUrl}
                    trustDto={trustDto}
                    kindLabel={kindLabel}
                    effectiveDaysLeft={effectiveDaysLeft}
                    isEvent={isEvent}
                    isExpiringSoon={isExpiringSoon}
                    locationLabel={locationLabel}
                    placeLabel={trimmedCity}
                    distanceLabel={formattedDistance}
                    isOwn={isOwn}
                    allowInquiries={allowInquiries}
                    creatorBalance={creatorBalance}
                    imageUri={imageUri}
                    imageFailed={imageFailed}
                    isImageLoading={isImageLoading}
                    shouldAutoLoad={shouldAutoLoad}
                    isWifiBlocked={isWifiBlocked}
                    manualLoadRequested={manualLoadRequested}
                    onRequestManualLoad={requestManualLoad}
                    onImageError={markImageFailed}
                    authorHops={authorHops}
                    mediaAutoLoadMaxHops={mediaAutoLoadMaxHops}
                    wifiOnly={wifiOnly}
                    onEditOwnAd={onEditOwnAd}
                    onInquire={onInquire}
                    onPay={onPay}
                    onOwnerClick={onOwnerClick}
                />
            )}
        </>
    );
};
