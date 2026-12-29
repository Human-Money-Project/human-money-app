// src/components/marketplace/AdDetailModal.tsx
import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
    ArrowRight,
    Calendar,
    Clock,
    Edit3,
    ExternalLink,
    Globe,
    Image as ImageIcon,
    ImageOff,
    Info,
    MapPin,
    MessageSquare,
    Tag,
    ZoomIn,
} from 'lucide-react';
import { AD_CATEGORY_LABEL_KEYS, Ad, VoucherTrustDto } from '../../types';
import type { ResolvedCreatorBalance } from '../../hooks/useCreatorBalances';
import { formatEventDateTime, getAdKindBadgeClass } from '../../utils/adEventFormat';
import { formatAdPricing } from '../../utils/adPricing';
import { buildOsmPointUrl, normalizeCoordinates } from '../../utils/geoUtils';
import { openStrictHttpsUrl } from '../../utils/externalLinks';
import { truncateUserId } from '../../utils/userIdHelper';
import { CreatorBalanceBadge } from '../common/CreatorBalanceBadge';
import { Advanced } from '../ui/Advanced';
import { Button } from '../ui/Button';
import { CopyButton } from '../ui/CopyButton';
import { ModalShell } from '../ui/ModalShell';
import { ImageLightbox, LightboxImageItem } from '../ui/ImageLightbox';
import { TrustBadge } from '../ui/TrustBadge';
import { UserAvatar } from '../ui/UserAvatar';
import { useAdImage } from './useAdImage';

interface ExtraAdImageTileProps {
    ownerDid: string;
    token: string;
    alt: string;
    index: number;
    isOwn?: boolean;
    authorHops?: number;
    mediaAutoLoadMaxHops: number;
    wifiOnly: boolean;
    forceLoad: boolean;
    externalFailed?: boolean;
    onUriChange?: (token: string, uri: string | null) => void;
    onOpen?: (token: string) => void;
}

const ExtraAdImageTile: React.FC<ExtraAdImageTileProps> = ({
    ownerDid,
    token,
    alt,
    index,
    isOwn,
    authorHops,
    mediaAutoLoadMaxHops,
    wifiOnly,
    forceLoad,
    externalFailed = false,
    onUriChange,
    onOpen,
}) => {
    const { t } = useTranslation();
    const {
        imageUri,
        imageFailed,
        isImageLoading,
        shouldAutoLoad,
        manualLoadRequested,
        requestManualLoad,
        markImageFailed,
    } = useAdImage({
        ownerDid,
        imageToken: token,
        isOwn,
        authorHops,
        mediaAutoLoadMaxHops,
        wifiOnly,
        forceLoad,
    });

    const isUnavailable = imageFailed || externalFailed;
    const resolvedUri = imageUri && !isUnavailable ? imageUri : null;

    useEffect(() => {
        onUriChange?.(token, resolvedUri);
    }, [token, resolvedUri, onUriChange]);

    if (resolvedUri) {
        return (
            <button
                type="button"
                onClick={() => onOpen?.(token)}
                aria-label={t('marketplace.enlargeImage', 'Bild vergrößern')}
                data-testid={`ad-detail-extra-image-btn-${index}`}
                className="relative group w-full h-32 sm:h-36 rounded-xl overflow-hidden bg-bg-app border border-theme-subtle/50 cursor-zoom-in focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-theme-primary/50"
            >
                <img
                    src={resolvedUri}
                    alt={alt}
                    data-testid={`ad-detail-extra-image-${index}`}
                    className="w-full h-full object-cover"
                    onError={markImageFailed}
                />
                <span
                    aria-hidden="true"
                    className="pointer-events-none absolute bottom-1.5 right-1.5 p-1.5 rounded-lg bg-black/55 text-white shadow-xs"
                >
                    <ZoomIn size={13} />
                </span>
            </button>
        );
    }
    if (isUnavailable) {
        return (
            <div
                data-testid={`ad-detail-extra-image-unavailable-${index}`}
                className="w-full h-32 sm:h-36 rounded-xl bg-bg-app border border-theme-subtle/60 text-theme-light flex flex-col items-center justify-center gap-1.5 text-xs"
            >
                <ImageOff size={16} className="text-theme-light/70" />
                <span>{t('marketplace.imageUnavailable', 'Bild nicht mehr verfügbar')}</span>
            </div>
        );
    }
    if (!shouldAutoLoad && !manualLoadRequested) {
        return (
            <button
                type="button"
                onClick={requestManualLoad}
                data-testid={`ad-detail-extra-image-load-${index}`}
                className="w-full h-32 sm:h-36 rounded-xl bg-bg-app border border-theme-subtle text-theme-primary flex flex-col items-center justify-center gap-1.5 text-xs font-semibold hover:bg-theme-primary/5 transition-colors"
            >
                <ImageIcon size={16} />
                <span>{t('marketplace.loadImageBtn')}</span>
            </button>
        );
    }
    if (isImageLoading) {
        return (
            <div
                className="w-full h-32 sm:h-36 rounded-xl bg-bg-app animate-pulse border border-theme-subtle/50"
                aria-hidden="true"
            />
        );
    }
    return null;
};

export interface AdDetailModalProps {
    isOpen: boolean;
    onClose: () => void;
    ad: Ad;
    ownerDid: string;
    displayName: string;
    ownerPictureUrl?: string | null;
    trustDto: VoucherTrustDto | null;
    kindLabel: string;
    effectiveDaysLeft: number;
    isEvent: boolean;
    isExpiringSoon: boolean;
    locationLabel: string;
    placeLabel?: string;
    distanceLabel?: string;
    isOwn?: boolean;
    allowInquiries?: boolean;
    creatorBalance?: ResolvedCreatorBalance | null;
    imageUri: string | null;
    imageFailed: boolean;
    isImageLoading: boolean;
    shouldAutoLoad: boolean;
    isWifiBlocked: boolean;
    manualLoadRequested: boolean;
    onRequestManualLoad: () => void;
    onImageError: () => void;
    authorHops?: number;
    mediaAutoLoadMaxHops?: number;
    wifiOnly?: boolean;
    onEditOwnAd?: (ad: Ad) => void;
    onInquire?: (ad: Ad, ownerDid: string, ownerName: string) => void;
    onPay?: (ownerDid: string) => void;
    onOwnerClick?: (ownerDid: string, isOwn?: boolean) => void;
}

export const AdDetailModal: React.FC<AdDetailModalProps> = ({
    isOpen,
    onClose,
    ad,
    ownerDid,
    displayName,
    ownerPictureUrl,
    trustDto,
    kindLabel,
    effectiveDaysLeft,
    isEvent,
    isExpiringSoon,
    locationLabel,
    placeLabel,
    distanceLabel,
    isOwn,
    allowInquiries,
    creatorBalance,
    imageUri,
    imageFailed,
    isImageLoading,
    shouldAutoLoad,
    isWifiBlocked,
    manualLoadRequested,
    onRequestManualLoad,
    onImageError,
    authorHops,
    mediaAutoLoadMaxHops = 2,
    wifiOnly = false,
    onEditOwnAd,
    onInquire,
    onPay,
    onOwnerClick,
}) => {
    const { t, i18n } = useTranslation();
    const [extraImageUris, setExtraImageUris] = useState<Record<string, string>>({});
    const [failedExtraTokens, setFailedExtraTokens] = useState<Record<string, true>>({});
    const [lightboxToken, setLightboxToken] = useState<string | null>(null);

    useEffect(() => {
        setExtraImageUris({});
        setFailedExtraTokens({});
        setLightboxToken(null);
    }, [ownerDid, ad.id]);

    useEffect(() => {
        if (!isOpen) setLightboxToken(null);
    }, [isOpen]);

    const handleExtraUriChange = useCallback((token: string, uri: string | null) => {
        setExtraImageUris((prev) => {
            if (uri) {
                if (prev[token] === uri) return prev;
                return { ...prev, [token]: uri };
            }
            if (!(token in prev)) return prev;
            const next = { ...prev };
            delete next[token];
            return next;
        });
    }, []);

    const lightboxImages = useMemo<LightboxImageItem[]>(() => {
        const items: LightboxImageItem[] = [];
        if (ad.imageToken && imageUri && !imageFailed) {
            items.push({
                id: ad.imageToken,
                src: imageUri,
                alt: ad.title,
            });
        }
        (ad.extraImageTokens ?? []).forEach((tok, idx) => {
            if (tok === ad.imageToken) return;
            const uri = extraImageUris[tok];
            if (uri) {
                items.push({
                    id: tok,
                    src: uri,
                    alt: `${ad.title} (${idx + 2})`,
                });
            }
        });
        return items;
    }, [ad.imageToken, ad.extraImageTokens, ad.title, imageUri, imageFailed, extraImageUris]);

    useEffect(() => {
        if (lightboxToken !== null && !lightboxImages.some((img) => img.id === lightboxToken)) {
            setLightboxToken(null);
        }
    }, [lightboxToken, lightboxImages]);

    const handleCloseLightbox = useCallback(() => setLightboxToken(null), []);

    const handleLightboxImageError = useCallback(
        (id: string) => {
            if (id === ad.imageToken) {
                onImageError();
            } else {
                setFailedExtraTokens((prev) => (prev[id] ? prev : { ...prev, [id]: true }));
                setExtraImageUris((prev) => {
                    if (!(id in prev)) return prev;
                    const next = { ...prev };
                    delete next[id];
                    return next;
                });
            }
        },
        [ad.imageToken, onImageError],
    );

    const inquiriesDisabled = !isOwn && !(ad.allowInquiries ?? allowInquiries ?? true);
    const showInquireBtn = Boolean(!isOwn && !inquiriesDisabled && onInquire);
    const showPayBtn = Boolean(!isOwn && ad.kind !== 'request' && onPay);
    const showEditBtn = Boolean(isOwn && onEditOwnAd);

    const expiryDateString = new Date(ad.expiresAt * 1000).toLocaleDateString();
    const normalizedEventCoords =
        isEvent && !ad.isRemote && ad.eventCoordinates ? normalizeCoordinates(ad.eventCoordinates) : null;
    const eventOsmUrl = normalizedEventCoords ? buildOsmPointUrl(normalizedEventCoords) : null;
    const eventPlaceText = isEvent && !ad.isRemote ? (placeLabel ?? ad.eventLocation?.trim() ?? '') : '';
    const showEventVenueRow = Boolean(isEvent && !ad.isRemote && (eventPlaceText || eventOsmUrl || distanceLabel));

    const ownerContent = (
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2.5 w-full">
            <div className="flex items-start sm:items-center gap-2.5 min-w-0 flex-1">
                <UserAvatar
                    size={36}
                    pictureUrl={ownerPictureUrl}
                    name={displayName}
                    rounded="full"
                />
                <div className="min-w-0 flex-1 text-left space-y-1">
                    <span className="text-sm font-bold text-theme-secondary group-hover:text-theme-primary truncate block transition-colors">
                        {displayName}
                    </span>
                    <Advanced>
                        <span className="text-[11px] font-mono text-theme-light truncate block">
                            {truncateUserId(ownerDid)}
                        </span>
                    </Advanced>
                    {!isOwn && <TrustBadge trust={trustDto} size="sm" interactive={!onOwnerClick} subject="person" />}
                </div>
            </div>
            {onOwnerClick && (
                <span className="inline-flex items-center gap-1 text-xs font-semibold text-theme-primary self-start sm:self-auto shrink-0">
                    <span>
                        {isOwn
                            ? t('marketplace.tabMine', 'Meins')
                            : t('marketplace.viewPersonCard', 'Visitenkarte ansehen')}
                    </span>
                    <ArrowRight size={13} className="shrink-0" />
                </span>
            )}
        </div>
    );

    return (
        <>
        <ModalShell
            isOpen={isOpen}
            onClose={onClose}
            maxWidth="lg"
            title={
                <div className="flex items-center gap-1.5 flex-wrap pb-2.5 border-b border-theme-subtle/40">
                    <span
                        className={`inline-flex items-center px-2.5 py-0.5 rounded-full text-[11px] font-bold uppercase tracking-wider ${getAdKindBadgeClass(ad.kind)}`}
                        data-testid="ad-detail-kind-badge"
                    >
                        {kindLabel}
                    </span>
                    {ad.category && ad.category !== 'other' && (
                        <span
                            className="inline-flex items-center px-2 py-0.5 rounded-full text-[11px] font-semibold bg-bg-app text-theme-secondary border border-theme-subtle"
                            data-testid="ad-detail-category-badge"
                        >
                            {t(AD_CATEGORY_LABEL_KEYS[ad.category])}
                        </span>
                    )}
                    {isOwn && (
                        <span
                            className="inline-flex items-center px-2.5 py-0.5 rounded-full text-[11px] font-bold bg-amber-50 text-amber-800 border border-amber-200"
                            data-testid="ad-detail-own-badge"
                        >
                            {t('marketplace.myAdBadge', 'Mein Inserat')}
                        </span>
                    )}
                    {ad.isRemote ? (
                        <span
                            className="inline-flex items-center gap-1 px-2.5 py-0.5 rounded-full text-[11px] font-semibold bg-indigo-50 text-indigo-700 border border-indigo-200"
                            data-testid="ad-detail-remote-badge"
                        >
                            <Globe size={11} />
                            <span>{t('marketplace.remoteBadge', 'Ortsunabhängig')}</span>
                        </span>
                    ) : !isEvent && locationLabel ? (
                        <span
                            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[11px] font-medium bg-bg-app text-theme-light border border-theme-subtle"
                            data-testid="ad-detail-location-badge"
                        >
                            <MapPin size={11} className="shrink-0" />
                            <span>{locationLabel}</span>
                        </span>
                    ) : null}
                    {isEvent && ad.eventAt && (
                        <span
                            className="inline-flex items-center gap-1 px-2.5 py-0.5 rounded-full text-xs font-semibold bg-violet-50 text-violet-800 border border-violet-200"
                            data-testid="ad-detail-event-date-badge"
                        >
                            <Calendar size={12} className="text-violet-600 shrink-0" />
                            <span>{formatEventDateTime(ad.eventAt, ad.eventAllDay, i18n.language)}</span>
                        </span>
                    )}
                </div>
            }
            footer={
                <div className="flex flex-col-reverse sm:flex-row sm:flex-wrap sm:items-center sm:justify-end gap-2 w-full">
                    {isOwn ? (
                        <>
                            <Button size="sm" variant="secondary" onClick={onClose} className="w-full sm:w-auto justify-center">
                                {t('common.close', 'Schließen')}
                            </Button>
                            {showEditBtn && onEditOwnAd && (
                                <Button
                                    size="sm"
                                    variant="primary"
                                    onClick={() => {
                                        onClose();
                                        onEditOwnAd(ad);
                                    }}
                                    className="w-full sm:w-auto justify-center flex items-center gap-1.5"
                                    data-testid="ad-edit-own-btn"
                                >
                                    <Edit3 size={14} className="shrink-0" />
                                    <span>{t('common.edit', 'Bearbeiten')}</span>
                                </Button>
                            )}
                        </>
                    ) : (
                        <>
                            {!showInquireBtn && !showPayBtn && (
                                <Button size="sm" variant="secondary" onClick={onClose} className="w-full sm:w-auto justify-center">
                                    {t('common.close', 'Schließen')}
                                </Button>
                            )}
                            {showInquireBtn && onInquire && (
                                <Button
                                    size="sm"
                                    variant={showPayBtn ? 'outline' : 'primary'}
                                    onClick={() => {
                                        onClose();
                                        onInquire(ad, ownerDid, displayName);
                                    }}
                                    className="w-full sm:w-auto justify-center flex items-center gap-1.5"
                                >
                                    <MessageSquare size={14} className="shrink-0" />
                                    <span>{t('messages.writeMessageBtn', 'Nachricht senden')}</span>
                                </Button>
                            )}
                            {showPayBtn && onPay && (
                                <Button
                                    size="sm"
                                    variant="primary"
                                    onClick={() => {
                                        onClose();
                                        onPay(ownerDid);
                                    }}
                                    className="w-full sm:w-auto justify-center flex items-center gap-1"
                                >
                                    <span>{t('marketplace.payBtn', 'Gutschein senden')}</span>
                                    <ArrowRight size={14} className="shrink-0" />
                                </Button>
                            )}
                        </>
                    )}
                </div>
            }
        >
            <div className="space-y-3.5">
                <h2 className="text-lg font-bold text-theme-secondary leading-snug break-words">
                    {ad.title}
                </h2>
                {showEventVenueRow && (
                    <div
                        className="flex flex-col gap-1.5 p-3 rounded-xl bg-violet-50/50 border border-violet-200/70"
                        data-testid="ad-detail-event-venue"
                    >
                        <div className="flex items-start justify-between gap-2 flex-wrap">
                            <div className="flex items-start gap-2 min-w-0 flex-1 text-sm text-theme-secondary">
                                <MapPin size={15} className="text-violet-600 shrink-0 mt-0.5" aria-hidden="true" />
                                <div className="min-w-0 break-words">
                                    {eventPlaceText && <span className="font-medium">{eventPlaceText}</span>}
                                    {distanceLabel && (
                                        <span className={`${eventPlaceText ? 'ml-1.5 ' : ''}text-xs text-theme-light`}>
                                            {eventPlaceText ? `· ${distanceLabel}` : distanceLabel}
                                        </span>
                                    )}
                                </div>
                            </div>
                            {eventOsmUrl && (
                                <button
                                    type="button"
                                    onClick={() => void openStrictHttpsUrl(eventOsmUrl)}
                                    data-testid="ad-detail-open-map-btn"
                                    className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-xs font-semibold bg-white text-violet-800 border border-violet-200 hover:border-violet-400 transition-colors cursor-pointer shrink-0"
                                >
                                    <span>{t('marketplace.openOnMapBtn', 'Auf Karte öffnen')}</span>
                                    <ExternalLink size={12} className="shrink-0" aria-hidden="true" />
                                </button>
                            )}
                        </div>
                        {normalizedEventCoords && (
                            <Advanced>
                                <div className="flex items-center gap-1.5 text-[11px] font-mono text-theme-light pl-6">
                                    <span data-testid="ad-detail-event-coords">{normalizedEventCoords}</span>
                                    <CopyButton value={normalizedEventCoords} iconOnly size="xs" />
                                </div>
                            </Advanced>
                        )}
                    </div>
                )}
                {ad.imageToken && (
                    imageUri && !imageFailed ? (
                        <button
                            type="button"
                            onClick={() => setLightboxToken(ad.imageToken!)}
                            aria-label={t('marketplace.enlargeImage', 'Bild vergrößern')}
                            data-testid="ad-detail-image-btn"
                            className="relative group w-full rounded-2xl overflow-hidden bg-bg-app border border-theme-subtle/50 cursor-zoom-in focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-theme-primary/50"
                        >
                            <img
                                src={imageUri}
                                alt={ad.title}
                                data-testid="ad-detail-image"
                                className="w-full max-h-[50vh] object-contain"
                                onError={onImageError}
                            />
                            <span
                                aria-hidden="true"
                                className="pointer-events-none absolute bottom-2 right-2 p-1.5 rounded-lg bg-black/55 text-white shadow-xs"
                            >
                                <ZoomIn size={14} />
                            </span>
                        </button>
                    ) : imageFailed ? (
                        <div
                            data-testid="ad-detail-image-unavailable"
                            className="flex items-center gap-2 px-3 py-2.5 rounded-xl bg-bg-app border border-theme-subtle/60 text-theme-light text-xs"
                        >
                            <ImageOff size={15} className="shrink-0 text-theme-light/70" />
                            <span>{t('marketplace.imageUnavailable', 'Bild nicht mehr verfügbar')}</span>
                        </div>
                    ) : !shouldAutoLoad && !manualLoadRequested ? (
                        <div
                            data-testid="ad-detail-image-placeholder"
                            className="flex flex-col sm:flex-row sm:items-center justify-between gap-2.5 p-3.5 rounded-xl bg-bg-app border border-theme-subtle text-xs text-theme-light"
                        >
                            <div className="flex items-center gap-2.5 min-w-0">
                                <div className="w-9 h-9 rounded-lg bg-theme-primary/10 text-theme-primary flex items-center justify-center shrink-0">
                                    <ImageIcon size={17} />
                                </div>
                                <span className="leading-snug">
                                    {isWifiBlocked
                                        ? t('marketplace.imageWifiOnlyHint')
                                        : t('marketplace.imageDeferredHint')}
                                </span>
                            </div>
                            <Button
                                type="button"
                                size="xs"
                                variant="outline"
                                onClick={onRequestManualLoad}
                                data-testid="ad-card-load-image-btn"
                                className="shrink-0 self-start sm:self-auto"
                            >
                                {t('marketplace.loadImageBtn')}
                            </Button>
                        </div>
                    ) : isImageLoading ? (
                        <div
                            data-testid="ad-detail-image-loading"
                            className="h-48 w-full rounded-2xl bg-bg-app animate-pulse border border-theme-subtle/50"
                            aria-hidden="true"
                        />
                    ) : null
                )}

                {ad.extraImageTokens && ad.extraImageTokens.length > 0 && (
                    <div
                        data-testid="ad-detail-extra-images"
                        className={`grid ${ad.extraImageTokens.length === 1 ? 'grid-cols-1' : 'grid-cols-2'} gap-2.5`}
                    >
                        {ad.extraImageTokens.map((tok, idx) => (
                            <ExtraAdImageTile
                                key={tok}
                                ownerDid={ownerDid}
                                token={tok}
                                alt={`${ad.title} (${idx + 2})`}
                                index={idx}
                                isOwn={isOwn}
                                authorHops={authorHops}
                                mediaAutoLoadMaxHops={mediaAutoLoadMaxHops}
                                wifiOnly={wifiOnly}
                                forceLoad={manualLoadRequested}
                                externalFailed={Boolean(failedExtraTokens[tok])}
                                onUriChange={handleExtraUriChange}
                                onOpen={setLightboxToken}
                            />
                        ))}
                    </div>
                )}

                {ad.text && (
                    <p
                        data-testid="ad-detail-text"
                        className="text-sm text-theme-secondary leading-relaxed whitespace-pre-line break-words"
                    >
                        {ad.text}
                    </p>
                )}

                {(ad.pricing || (!isOwn && creatorBalance && creatorBalance.activeCount > 0)) && (
                    <div className="flex flex-wrap items-center gap-2">
                        {ad.pricing && (
                            <div className="inline-flex items-center gap-1.5 px-3 py-1 rounded-xl bg-theme-primary/5 text-theme-primary text-xs font-semibold border border-theme-primary/10">
                                <Tag size={13} />
                                <span>{formatAdPricing(ad.pricing, t)}</span>
                            </div>
                        )}
                        {!isOwn && <CreatorBalanceBadge balance={creatorBalance} />}
                    </div>
                )}

                {!isEvent && (
                    <div
                        className={`flex items-center gap-1.5 text-xs ${
                            isExpiringSoon ? 'text-amber-700 font-semibold' : 'text-theme-light'
                        }`}
                    >
                        <Clock size={13} className="shrink-0" />
                        <span>
                            {t('marketplace.daysLeftTooltip', 'Gültig bis {{date}} (noch {{days}} Tage)', {
                                date: expiryDateString,
                                days: effectiveDaysLeft,
                            })}
                        </span>
                    </div>
                )}

                {inquiriesDisabled && (
                    <div
                        data-testid="ad-detail-inquiries-disabled-notice"
                        className="flex items-start gap-2 p-2.5 rounded-xl bg-bg-app border border-theme-subtle text-xs text-theme-light leading-snug"
                    >
                        <Info size={14} className="shrink-0 mt-0.5 text-theme-light" aria-hidden="true" />
                        <span>
                            {t(
                                'marketplace.inquiriesDisabledViewerNotice',
                                'Diese Person nimmt aktuell keine Anfragen von neuen Kontakten über das Online-Postfach an.',
                            )}
                        </span>
                    </div>
                )}

                <div className="pt-3 border-t border-theme-subtle/50">
                    {onOwnerClick ? (
                        <button
                            type="button"
                            onClick={() => {
                                onClose();
                                if (isOwn) {
                                    onOwnerClick(ownerDid, true);
                                } else {
                                    onOwnerClick(ownerDid);
                                }
                            }}
                            data-testid="ad-detail-owner-btn"
                            className="w-full p-2.5 -mx-2.5 rounded-xl hover:bg-bg-app transition-colors group cursor-pointer"
                            title={isOwn ? t('marketplace.tabMine', 'Meins') : t('marketplace.viewPersonCard', 'Visitenkarte ansehen')}
                        >
                            {ownerContent}
                        </button>
                    ) : (
                        <div className="py-1">{ownerContent}</div>
                    )}
                </div>
            </div>
        </ModalShell>
        <ImageLightbox
            images={lightboxImages}
            activeId={lightboxToken}
            onActiveIdChange={setLightboxToken}
            onClose={handleCloseLightbox}
            onImageError={handleLightboxImageError}
            ariaLabel={ad.title}
        />
        </>
    );
};
