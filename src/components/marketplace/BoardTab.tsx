// src/components/marketplace/BoardTab.tsx
import React, { useState, useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { Search, Plus, Cloud, FileUp, RotateCcw, MapPin, Check } from 'lucide-react';
import {
    AD_CATEGORIES,
    AD_CATEGORY_LABEL_KEYS,
    Ad,
    AdCategory,
    FrontendBoardItem,
    FrontendMarketPerson,
    FrontendMyMarketProfile,
} from '../../types';
import { AdCard, resolveAuthorHops } from './AdCard';
import { PermanentOfferCard } from './PermanentOfferCard';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { resolveAdPlace } from '../../utils/adEventFormat';
import { calculateDistanceKm, normalizeCoordinates } from '../../utils/geoUtils';
import {
    buildPermanentOfferItems,
    filterPermanentOffers,
    readShowPermanentOffers,
    writeShowPermanentOffers,
} from '../../utils/boardSkills';
import { findByDidKey, isExactSameUserId } from '../../utils/userIdHelper';
import { useCreatorBalances } from '../../hooks/useCreatorBalances';

export interface BoardTabProps {
    items: FrontendBoardItem[];
    people?: FrontendMarketPerson[];
    myProfile?: FrontendMyMarketProfile;
    myCoordinates?: string | null;
    searchOriginLabel?: string | null;
    onOpenSearchOrigin?: () => void;
    maxDistanceKm?: number | null;
    onMaxDistanceChange?: (val: number | null) => void;
    hasSyncService: boolean;
    onCreateAd: () => void;
    onImportCard: () => void;
    onNavigateToSyncSettings: () => void;
    onOpenProfileEditor?: () => void;
    onInquire?: (ad: Ad, ownerDid: string, ownerName: string) => void;
    onPay?: (ownerDid: string) => void;
    onOwnerClick?: (ownerDid: string, isOwn?: boolean) => void;
    onEditOwnAd?: (ad: Ad) => void;
    onMarkAdSeen?: (adId: string) => void;
    onMarkAllSeen?: () => void;
    myPictureUrl?: string | null;
    mediaAutoLoadMaxHops?: number;
    wifiOnly?: boolean;
}

export type BoardFilter = 'all' | 'offer' | 'request' | 'event';
export type BoardCategoryFilter = 'all' | AdCategory;

function resolveOwnerPerson(
    people: FrontendMarketPerson[] | undefined,
    item: FrontendBoardItem,
): FrontendMarketPerson | undefined {
    if (!people || people.length === 0) return undefined;
    return people.find((p) => isExactSameUserId(p.did, item.ownerDid));
}

export const BoardTab: React.FC<BoardTabProps> = ({
    items,
    people,
    myProfile,
    myCoordinates,
    searchOriginLabel,
    onOpenSearchOrigin,
    maxDistanceKm,
    onMaxDistanceChange,
    hasSyncService,
    onCreateAd,
    onImportCard,
    onNavigateToSyncSettings,
    onOpenProfileEditor,
    onInquire,
    onPay,
    onOwnerClick,
    onEditOwnAd,
    onMarkAdSeen,
    onMarkAllSeen,
    myPictureUrl,
    mediaAutoLoadMaxHops = 2,
    wifiOnly = false,
}) => {
    const { t } = useTranslation();
    const { getActiveBalanceForDid } = useCreatorBalances();
    const [searchQuery, setSearchQuery] = useState('');
    const [filterKind, setFilterKind] = useState<BoardFilter>('all');
    const [filterCategory, setFilterCategory] = useState<BoardCategoryFilter>('all');
    const [internalMaxDistance, setInternalMaxDistance] = useState<number | null>(null);
    const [showPermanentOffers, setShowPermanentOffers] = useState<boolean>(() => readShowPermanentOffers());

    const handleTogglePermanentOffers = (checked: boolean) => {
        setShowPermanentOffers(checked);
        writeShowPermanentOffers(checked);
    };

    const effectiveMaxDistance = maxDistanceKm !== undefined ? maxDistanceKm : internalMaxDistance;
    const setEffectiveMaxDistance = onMaxDistanceChange || setInternalMaxDistance;
    const hasCoords = Boolean(myCoordinates && normalizeCoordinates(myCoordinates));

    const hopsByDid = useMemo(() => {
        const map = new Map<string, number>();
        if (!people) return map;
        for (const p of people) {
            const hops = resolveAuthorHops(p.sources);
            if (!map.has(p.did)) {
                map.set(p.did, hops);
            }
        }
        return map;
    }, [people]);

    const categoryOptions = useMemo(() => {
        const counts = new Map<AdCategory, number>();
        let hasConcreteCategory = false;
        for (const item of items) {
            const cat: AdCategory = item.ad.category ?? 'other';
            if (cat !== 'other') {
                hasConcreteCategory = true;
            }
            counts.set(cat, (counts.get(cat) ?? 0) + 1);
        }
        if (!hasConcreteCategory) return [];
        return AD_CATEGORIES
            .filter((cat) => (counts.get(cat) ?? 0) > 0)
            .map((cat) => ({ category: cat, count: counts.get(cat) ?? 0 }));
    }, [items]);

    const effectiveFilterCategory: BoardCategoryFilter =
        filterCategory === 'all' || categoryOptions.some((o) => o.category === filterCategory)
            ? filterCategory
            : 'all';

    const filteredItems = useMemo(() => {
        const result = items.filter((item) => {
            // Kind filter
            if (filterKind !== 'all' && item.ad.kind !== filterKind) {
                return false;
            }
            // Category filter
            if (effectiveFilterCategory !== 'all' && (item.ad.category ?? 'other') !== effectiveFilterCategory) {
                return false;
            }
            const ownerPerson = resolveOwnerPerson(people, item);
            const ownerCity = ownerPerson?.profile.address?.city?.trim() || '';
            const ownerCoords = ownerPerson?.profile.coordinates;
            const resolvedPlace = resolveAdPlace(item.ad, ownerCity, ownerCoords);
            // Search query filter (title, text, owner name & resolved place)
            if (searchQuery.trim()) {
                const query = searchQuery.trim().toLowerCase();
                const titleMatch = item.ad.title.toLowerCase().includes(query);
                const textMatch = item.ad.text ? item.ad.text.toLowerCase().includes(query) : false;
                const ownerMatch = item.ownerName.toLowerCase().includes(query);
                const placeMatch = resolvedPlace.label
                    ? resolvedPlace.label.toLowerCase().includes(query)
                    : false;
                if (!titleMatch && !textMatch && !ownerMatch && !placeMatch) {
                    return false;
                }
            }
            // Distance filter (events strictly use eventCoordinates; never home coords)
            if (effectiveMaxDistance !== null && effectiveMaxDistance > 0 && hasCoords) {
                if (item.isOwn) {
                    return true;
                }
                if (!item.ad.isRemote) {
                    if (!resolvedPlace.coordinates) {
                        return false;
                    }
                    const dist = calculateDistanceKm(myCoordinates, resolvedPlace.coordinates);
                    if (dist === null || dist > effectiveMaxDistance) {
                        return false;
                    }
                }
            }
            return true;
        });

        if (filterKind === 'event') {
            return [...result].sort((a, b) => {
                const timeA = a.ad.eventAt ?? a.ad.expiresAt;
                const timeB = b.ad.eventAt ?? b.ad.expiresAt;
                return timeA !== timeB ? timeA - timeB : a.ad.id.localeCompare(b.ad.id);
            });
        }

        return result;
    }, [items, people, filterKind, effectiveFilterCategory, searchQuery, effectiveMaxDistance, myCoordinates, hasCoords]);

    const unknownPersonLabel = t('marketplace.unknownPerson', 'Unbekannte Person');
    const allPermanentOffers = useMemo(
        () => buildPermanentOfferItems(people, myProfile, unknownPersonLabel),
        [people, myProfile, unknownPersonLabel],
    );

    const filteredPermanentOffers = useMemo(
        () =>
            filterPermanentOffers(allPermanentOffers, {
                filterKind,
                filterCategory: effectiveFilterCategory,
                searchQuery,
                maxDistanceKm: effectiveMaxDistance,
                myCoordinates,
                hasCoords,
            }),
        [
            allPermanentOffers,
            filterKind,
            effectiveFilterCategory,
            searchQuery,
            effectiveMaxDistance,
            myCoordinates,
            hasCoords,
        ],
    );

    const newAdsCount = useMemo(
        () => items.filter((item) => item.isNew).length,
        [items],
    );
    const isBoardEmptyOverall = items.length === 0 && allPermanentOffers.length === 0;
    const hasPermanentSection = filteredPermanentOffers.length > 0;
    const hasAnyVisibleResult = filteredItems.length > 0 || hasPermanentSection;

    return (
        <div className="space-y-2.5 sm:space-y-4">
            {/* Missing coords hint only when user already has an active distance filter */}
            {effectiveMaxDistance !== null && effectiveMaxDistance > 0 && !hasCoords && !isBoardEmptyOverall && (
                <div
                    className="p-3 rounded-xl bg-amber-50 border border-amber-200 text-amber-900 text-xs flex items-center justify-between gap-2 flex-wrap"
                    data-testid="missing-coordinates-hint"
                >
                    <div className="flex items-center gap-2">
                        <MapPin size={14} className="text-amber-600 shrink-0" />
                        <span>
                            {onOpenSearchOrigin
                                ? t(
                                      'marketplace.searchOrigin.missingFilterHint',
                                      'Suchort wählen, um nach Umkreis zu filtern.',
                                  )
                                : t(
                                      'marketplace.radiusDisabledNoLocationHint',
                                      'Standort in deiner Visitenkarte angeben, um nach Umkreis zu filtern.',
                                  )}
                        </span>
                    </div>
                    <div className="flex items-center gap-3">
                        {onOpenSearchOrigin && (
                            <button
                                type="button"
                                onClick={onOpenSearchOrigin}
                                data-testid="board-missing-search-origin-btn"
                                className="font-bold text-theme-primary hover:underline cursor-pointer"
                            >
                                {t('marketplace.searchOrigin.chooseChip', 'Suchort wählen')}
                            </button>
                        )}
                        <button
                            type="button"
                            onClick={() => setEffectiveMaxDistance(null)}
                            data-testid="board-reset-distance-btn"
                            className="font-bold text-amber-800 hover:underline cursor-pointer"
                        >
                            {t('marketplace.resetFilterBtn', 'Filter zurücksetzen')}
                        </button>
                    </div>
                </div>
            )}

            {/* Filter toolbar: Search + Radius on 1 compact mobile row (+ Category compact below on mobile) + 4 Kind chips in 1 row */}
            {!isBoardEmptyOverall && (
                <div className="flex flex-col lg:flex-row items-stretch lg:items-center justify-between gap-2 lg:gap-3">
                    <div className="flex flex-col sm:flex-row sm:items-center gap-2 flex-1 min-w-0 lg:max-w-xl">
                        {/* Search + Radius always share one compact row on mobile */}
                        <div className="flex items-center gap-1.5 sm:gap-2 flex-1 min-w-0" data-testid="board-search-radius-row">
                            <div className="relative flex-1 min-w-0">
                                <Search
                                    size={15}
                                    className="absolute left-3 top-1/2 -translate-y-1/2 text-theme-light pointer-events-none"
                                    aria-hidden="true"
                                />
                                <Input
                                    value={searchQuery}
                                    onChange={(e) => setSearchQuery(e.target.value)}
                                    placeholder={t('marketplace.searchBoardPlaceholder', 'Pinnwand durchsuchen...')}
                                    className="pl-8 sm:pl-9 bg-white border-theme-subtle"
                                    data-testid="board-search-input"
                                />
                            </div>
                            {hasCoords ? (
                                <div className="relative shrink-0">
                                    <MapPin
                                        size={13}
                                        className="absolute left-2.5 top-1/2 -translate-y-1/2 text-theme-light pointer-events-none"
                                        aria-hidden="true"
                                    />
                                    <select
                                        value={effectiveMaxDistance === null ? '' : String(effectiveMaxDistance)}
                                        onChange={(e) => setEffectiveMaxDistance(e.target.value === '' ? null : Number(e.target.value))}
                                        className="pl-7 pr-7 py-2 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer"
                                        data-testid="board-radius-select"
                                        aria-label={t('marketplace.radiusLabel', 'Umkreis')}
                                    >
                                        <option value="">{t('marketplace.radiusAll', 'Alle')}</option>
                                        <option value="10">{t('marketplace.radius10', '≤ 10 km')}</option>
                                        <option value="25">{t('marketplace.radius25', '≤ 25 km')}</option>
                                        <option value="50">{t('marketplace.radius50', '≤ 50 km')}</option>
                                        <option value="100">{t('marketplace.radius100', '≤ 100 km')}</option>
                                    </select>
                                </div>
                            ) : (
                                (onOpenSearchOrigin || onOpenProfileEditor) && (
                                    <button
                                        type="button"
                                        onClick={onOpenSearchOrigin || onOpenProfileEditor}
                                        data-testid="board-set-location-chip"
                                        aria-label={t('marketplace.searchOrigin.chooseChip', 'Suchort wählen')}
                                        className="inline-flex items-center justify-center gap-1 px-2.5 sm:px-3 py-2 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary hover:text-theme-primary hover:border-theme-primary/40 transition-colors cursor-pointer shrink-0"
                                    >
                                        <MapPin size={13} className="text-theme-primary shrink-0" aria-hidden="true" />
                                        <span className="sm:hidden">{t('marketplace.searchOrigin.shortChip', 'Suchort')}</span>
                                        <span className="hidden sm:inline">{t('marketplace.searchOrigin.chooseChip', 'Suchort wählen')}</span>
                                    </button>
                                )
                            )}
                        </div>
                        {hasCoords && onOpenSearchOrigin && (
                            <button
                                type="button"
                                onClick={onOpenSearchOrigin}
                                data-testid="board-search-origin-chip"
                                className="w-full sm:w-auto max-w-full inline-flex items-center justify-center gap-1.5 px-2.5 py-1.5 sm:py-2 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary hover:text-theme-primary hover:border-theme-primary/40 transition-colors cursor-pointer shrink-0"
                            >
                                <MapPin size={13} className="text-theme-primary shrink-0" aria-hidden="true" />
                                <span className="truncate max-w-[180px]">
                                    {searchOriginLabel
                                        ? t('marketplace.searchOrigin.activeChip', 'Suchort: {{place}}', {
                                              place: searchOriginLabel,
                                          })
                                        : t('marketplace.searchOrigin.chooseChip', 'Suchort wählen')}
                                </span>
                            </button>
                        )}
                        {categoryOptions.length > 0 && (
                            <select
                                value={effectiveFilterCategory}
                                onChange={(e) => setFilterCategory(e.target.value as BoardCategoryFilter)}
                                className="w-full sm:w-auto pl-3 pr-7 py-1.5 sm:py-2 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer shrink-0"
                                data-testid="board-category-select"
                                aria-label={t('marketplace.adCategoryLabel', 'Kategorie')}
                            >
                                <option value="all">{t('marketplace.categoryFilterAll', 'Alle Kategorien')}</option>
                                {categoryOptions.map(({ category: cat, count }) => (
                                    <option key={cat} value={cat}>
                                        {`${t(AD_CATEGORY_LABEL_KEYS[cat])} (${count})`}
                                    </option>
                                ))}
                            </select>
                        )}
                    </div>

                    {/* Filter chips: Alle / Angebote / Gesuche / Termine in 1 row on mobile */}
                    <div
                        className="grid grid-cols-4 sm:inline-flex gap-1 w-full sm:w-auto rounded-xl p-1 bg-bg-app border border-theme-subtle"
                        data-testid="board-filter-chips"
                    >
                        <button
                            type="button"
                            onClick={() => setFilterKind('all')}
                            className={`px-1.5 sm:px-3 py-1.5 rounded-lg text-[11px] sm:text-xs font-bold whitespace-nowrap truncate transition-all ${
                                filterKind === 'all'
                                    ? 'bg-white text-theme-primary shadow-xs'
                                    : 'text-theme-light hover:text-theme-secondary'
                            }`}
                            data-testid="filter-chip-all"
                        >
                            {t('marketplace.filterAll', 'Alle')}
                        </button>
                        <button
                            type="button"
                            onClick={() => setFilterKind('offer')}
                            className={`px-1.5 sm:px-3 py-1.5 rounded-lg text-[11px] sm:text-xs font-bold whitespace-nowrap truncate transition-all ${
                                filterKind === 'offer'
                                    ? 'bg-white text-emerald-700 shadow-xs'
                                    : 'text-theme-light hover:text-theme-secondary'
                            }`}
                            data-testid="filter-chip-offers"
                        >
                            {t('marketplace.filterOffers', 'Angebote')}
                        </button>
                        <button
                            type="button"
                            onClick={() => setFilterKind('request')}
                            className={`px-1.5 sm:px-3 py-1.5 rounded-lg text-[11px] sm:text-xs font-bold whitespace-nowrap truncate transition-all ${
                                filterKind === 'request'
                                    ? 'bg-white text-sky-700 shadow-xs'
                                    : 'text-theme-light hover:text-theme-secondary'
                            }`}
                            data-testid="filter-chip-requests"
                        >
                            {t('marketplace.filterRequests', 'Gesuche')}
                        </button>
                        <button
                            type="button"
                            onClick={() => setFilterKind('event')}
                            className={`px-1.5 sm:px-3 py-1.5 rounded-lg text-[11px] sm:text-xs font-bold whitespace-nowrap truncate transition-all ${
                                filterKind === 'event'
                                    ? 'bg-white text-violet-700 shadow-xs'
                                    : 'text-theme-light hover:text-theme-secondary'
                            }`}
                            data-testid="filter-chip-events"
                        >
                            {t('marketplace.filterEvents', 'Termine')}
                        </button>
                    </div>
                </div>
            )}

            {/* List or Empty States */}
            {hasAnyVisibleResult ? (
                <div className="space-y-3 sm:space-y-4">
                    {newAdsCount > 0 && (
                        <div
                            className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 rounded-xl bg-theme-primary/5 border border-theme-primary/20"
                            data-testid="board-new-ads-bar"
                        >
                            <span className="text-xs font-semibold text-theme-primary">
                                {newAdsCount === 1
                                    ? t('marketplace.newAdsCountSingle', '1 neues Inserat')
                                    : t('marketplace.newAdsCountPlural', '{{count}} neue Inserate', {
                                          count: newAdsCount,
                                      })}
                            </span>
                            {onMarkAllSeen && (
                                <button
                                    type="button"
                                    onClick={onMarkAllSeen}
                                    data-testid="board-mark-all-seen-btn"
                                    className="inline-flex items-center gap-1 text-xs font-bold text-theme-primary hover:underline cursor-pointer"
                                >
                                    <Check size={13} aria-hidden="true" />
                                    <span>{t('marketplace.markAllSeenBtn', 'Alle als gesehen markieren')}</span>
                                </button>
                            )}
                        </div>
                    )}
                    {filteredItems.length > 0 ? (
                        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 gap-2.5 sm:gap-3">
                            {filteredItems.map((item) => {
                                const targetOwnerDid = item.ownerDid;
                                const ownerPerson = resolveOwnerPerson(people, item);
                                const ownerCity = ownerPerson?.profile.address?.city?.trim() || null;
                                const ownerCoords = ownerPerson?.profile.coordinates;
                                const resolvedPlace = resolveAdPlace(item.ad, ownerCity, ownerCoords);
                                const distanceKm =
                                    !item.isOwn && !item.ad.isRemote && hasCoords && resolvedPlace.coordinates
                                        ? calculateDistanceKm(myCoordinates, resolvedPlace.coordinates)
                                        : null;
                                return (
                                    <AdCard
                                        key={item.ad.id}
                                        ad={item.ad}
                                        ownerDid={targetOwnerDid}
                                        ownerName={item.ownerName}
                                        ownerPictureUrl={item.isOwn ? myPictureUrl : ownerPerson?.profile.pictureUrl}
                                        trust={item.trust}
                                        wotTrust={item.wotTrust ?? ownerPerson?.wotTrust}
                                        daysLeft={item.daysLeft}
                                        isOwn={item.isOwn}
                                        isNew={item.isNew}
                                        allowInquiries={ownerPerson?.allowInquiries}
                                        ownerCity={ownerCity}
                                        distanceKm={distanceKm}
                                        authorHops={
                                            item.isOwn
                                                ? 0
                                                : (findByDidKey(hopsByDid, targetOwnerDid) ?? findByDidKey(hopsByDid, item.ownerDid) ?? 99)
                                        }
                                        mediaAutoLoadMaxHops={mediaAutoLoadMaxHops}
                                        wifiOnly={wifiOnly}
                                        creatorBalance={!item.isOwn ? getActiveBalanceForDid(targetOwnerDid) : null}
                                        onEditOwnAd={onEditOwnAd}
                                        onOpenDetail={item.isNew && onMarkAdSeen ? () => onMarkAdSeen(item.ad.id) : undefined}
                                        onInquire={onInquire}
                                        onPay={onPay ? () => onPay(targetOwnerDid) : undefined}
                                        onOwnerClick={onOwnerClick}
                                    />
                                );
                            })}
                        </div>
                    ) : items.length === 0 ? (
                        <div
                            className="flex flex-wrap items-center justify-between gap-2 px-3 py-2.5 rounded-xl bg-bg-app border border-theme-subtle"
                            data-testid="board-no-current-ads-hint"
                        >
                            <p className="text-xs text-theme-light">
                                {t('marketplace.noCurrentAdsHint', 'Aktuell keine befristeten Inserate.')}
                            </p>
                            <Button size="xs" variant="outline" onClick={onCreateAd} className="inline-flex items-center gap-1">
                                <Plus size={13} aria-hidden="true" />
                                <span>{t('marketplace.createAdBtn', 'Inserat aufgeben')}</span>
                            </Button>
                        </div>
                    ) : null}

                    {hasPermanentSection && (
                        <section className="space-y-2.5" data-testid="permanent-offers-section">
                            <div
                                className={`flex items-center justify-between gap-2 ${
                                    filteredItems.length > 0 ? 'pt-2 border-t border-theme-subtle/70' : ''
                                }`}
                            >
                                <h2 className="text-xs font-bold text-theme-secondary truncate">
                                    {t('marketplace.permanentOffersSectionTitle', 'Dauerangebote aus Visitenkarten')}{' '}
                                    <span className="text-theme-light font-semibold">({filteredPermanentOffers.length})</span>
                                </h2>
                                <label className="inline-flex items-center gap-1.5 text-xs font-medium text-theme-secondary cursor-pointer select-none shrink-0">
                                    <input
                                        type="checkbox"
                                        checked={showPermanentOffers}
                                        onChange={(e) => handleTogglePermanentOffers(e.target.checked)}
                                        data-testid="toggle-permanent-offers-checkbox"
                                        className="rounded border-theme-subtle text-theme-primary focus:ring-theme-primary/30 cursor-pointer"
                                    />
                                    <span>{t('marketplace.permanentOffersToggleLabel', 'Anzeigen')}</span>
                                </label>
                            </div>

                            {showPermanentOffers && (
                                <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 gap-2.5 sm:gap-3">
                                    {filteredPermanentOffers.map((item) => {
                                        const distanceKm =
                                            !item.isOwn && !item.skill.isRemote && hasCoords && item.ownerCoordinates
                                                ? calculateDistanceKm(myCoordinates, item.ownerCoordinates)
                                                : null;
                                        return (
                                            <PermanentOfferCard
                                                key={item.id}
                                                item={item}
                                                distanceKm={distanceKm}
                                                creatorBalance={!item.isOwn ? getActiveBalanceForDid(item.ownerDid) : null}
                                                onOpenOwnProfile={onOpenProfileEditor}
                                                onOwnerClick={onOwnerClick}
                                            />
                                        );
                                    })}
                                </div>
                            )}
                        </section>
                    )}
                </div>
            ) : isBoardEmptyOverall ? (
                /* Empty state when the board has zero items */
                !hasSyncService ? (
                    <div className="p-8 sm:p-12 rounded-3xl bg-white border border-theme-subtle text-center space-y-4 max-w-xl mx-auto my-6">
                        <div className="w-14 h-14 rounded-2xl bg-theme-primary/10 text-theme-primary flex items-center justify-center mx-auto">
                            <Cloud size={28} />
                        </div>
                        <div className="space-y-1.5">
                            <h3 className="text-base font-bold text-theme-secondary">
                                {t('marketplace.emptyBoardNoSyncTitle', 'Keine Inserate vorhanden')}
                            </h3>
                            <p className="text-xs text-theme-light leading-relaxed max-w-md mx-auto">
                                {t(
                                    'marketplace.emptyBoardNoSyncDesc',
                                    'Ohne Online-Postfach siehst du nur Inserate von Visitenkarten, die du direkt bekommen hast.'
                                )}
                            </p>
                        </div>
                        <div className="flex flex-wrap items-center justify-center gap-3 pt-2">
                            <Button variant="primary" onClick={onNavigateToSyncSettings} className="flex items-center gap-2">
                                <Cloud size={16} />
                                <span>{t('marketplace.setupSyncBtn', 'Online-Postfach einrichten')}</span>
                            </Button>
                            <Button variant="outline" onClick={onImportCard} className="flex items-center gap-2">
                                <FileUp size={16} />
                                <span>{t('marketplace.openCardFromFileBtn', 'Visitenkarte aus Datei öffnen')}</span>
                            </Button>
                        </div>
                    </div>
                ) : (
                    <div className="p-8 sm:p-12 rounded-3xl bg-white border border-theme-subtle text-center space-y-4 max-w-xl mx-auto my-6">
                        <div className="w-14 h-14 rounded-2xl bg-theme-primary/10 text-theme-primary flex items-center justify-center mx-auto">
                            <Plus size={28} />
                        </div>
                        <div className="space-y-1.5">
                            <h3 className="text-base font-bold text-theme-secondary">
                                {t('marketplace.emptyBoardWithSyncTitle', 'Noch keine Inserate in deinem Umfeld')}
                            </h3>
                            <p className="text-xs text-theme-light leading-relaxed max-w-md mx-auto">
                                {t('marketplace.emptyBoardWithSyncDesc', 'Noch keine Inserate in deinem Umfeld. Sei der Erste!')}
                            </p>
                        </div>
                        <div className="pt-2">
                            <Button variant="primary" onClick={onCreateAd} className="flex items-center gap-2">
                                <Plus size={16} />
                                <span>{t('marketplace.createAdBtn', 'Inserat aufgeben')}</span>
                            </Button>
                        </div>
                    </div>
                )
            ) : (
                /* Empty state when filter/search yields no results */
                <div className="p-8 rounded-2xl bg-bg-app border border-theme-subtle text-center space-y-3 max-w-md mx-auto my-6">
                    <p className="text-xs text-theme-light">
                        {t('marketplace.noFilterResults', 'Keine Inserate entsprechen deinen Suchkriterien.')}
                    </p>
                    <Button
                        size="xs"
                        variant="outline"
                        onClick={() => {
                            setSearchQuery('');
                            setFilterKind('all');
                            setFilterCategory('all');
                            setEffectiveMaxDistance(null);
                        }}
                        className="flex items-center gap-1.5 mx-auto"
                    >
                        <RotateCcw size={13} />
                        <span>{t('marketplace.resetFilterBtn', 'Filter zurücksetzen')}</span>
                    </Button>
                </div>
            )}
        </div>
    );
};
