// src/components/marketplace/useProfileCardEditor.ts
import { useCallback, useEffect, useRef, useState } from 'react';
import {
    GeoPlacePendingState,
} from '../geo/GeoPlacePicker';
import type { PrimaryOriginAnchor } from '../geo/GeoRegionEditor';
import {
    loadMarketSearchOrigin,
    resolveSearchOriginLabelFromGps,
    saveMarketSearchOrigin,
} from '../../utils/marketSearchOrigin';
import { useTranslation } from 'react-i18next';
import {
    CardFieldVisibility,
    FieldAudience,
    FrontendMyMarketProfile,
    FrontendSaveMyMarketProfileRequest,
    FrontendUserProfile,
    Skill,
} from '../../types';
import {
    CoordinatePrecision,
    GeoLocationError,
    geocodeAddress,
    getCurrentLocation,
    inferCoordinatePrecision,
    isAbortError,
    isGeoLocationError,
    normalizeGeoList,
    parseGeoCircle,
    roundCoordinates,
} from '../../utils/geoUtils';
import { compressAvatarToWebpDataUri } from '../../utils/imageCompression';
import { isSpecifiedIsoGender, normalizeProfileGender } from '../../utils/gender';
import { translateError } from '../../utils/errorHelper';
import { ReachHops, normalizeReachHops } from '../settings/ReachChainSelector';

export type CardPresetId = 'private' | 'local' | 'business';
export type CoordNotice = 'autoSwitchedToDirect' | 'presetResetToCoarse';

export const MAX_SKILLS_PER_CARD = 8;
export const MAX_SKILL_TITLE_CHARS = 60;
export const MAX_SKILL_TEXT_CHARS = 400;
export const MAX_SKILL_PRICING_CHARS = 40;

export const CARD_VISIBILITY_PRESETS: Record<CardPresetId, CardFieldVisibility> = {
    private: {
        name: 'everyone',
        city: 'everyone',
        coordinates: 'everyone',
        organization: 'contacts',
        community: 'contacts',
        email: 'contacts',
        phone: 'contacts',
        picture: 'contacts',
        url: 'contacts',
        street: 'nobody',
        gender: 'nobody',
    },
    local: {
        name: 'everyone',
        organization: 'everyone',
        community: 'everyone',
        city: 'everyone',
        picture: 'everyone',
        url: 'everyone',
        coordinates: 'everyone',
        street: 'nobody',
        email: 'contacts',
        phone: 'contacts',
        gender: 'nobody',
    },
    business: {
        name: 'everyone',
        organization: 'everyone',
        community: 'everyone',
        city: 'everyone',
        picture: 'everyone',
        url: 'everyone',
        email: 'everyone',
        phone: 'everyone',
        coordinates: 'everyone',
        street: 'nobody',
        gender: 'nobody',
    },
};

const VISIBILITY_KEYS: (keyof CardFieldVisibility)[] = [
    'name',
    'organization',
    'community',
    'city',
    'street',
    'email',
    'phone',
    'coordinates',
    'gender',
    'url',
    'picture',
];

export function detectCardPreset(vis: CardFieldVisibility): CardPresetId | 'custom' {
    for (const id of ['local', 'private', 'business'] as const) {
        const preset = CARD_VISIBILITY_PRESETS[id];
        if (VISIBILITY_KEYS.every((k) => vis[k] === preset[k])) {
            return id;
        }
    }
    return 'custom';
}

function clampStreetVisibility(vis: CardFieldVisibility): CardFieldVisibility {
    return {
        ...vis,
        street: vis.street === 'everyone' ? 'contacts' : vis.street,
    };
}

export function formatGeoCircleCenterCoords(entry: string | undefined): string | undefined {
    const circle = entry ? parseGeoCircle(entry) : null;
    return circle ? `${circle.lat.toFixed(2)}, ${circle.lon.toFixed(2)}` : undefined;
}

function roundProfileCoordinatesIfPublic(
    profile: FrontendUserProfile,
    coordinatesAudience: FieldAudience,
): FrontendUserProfile {
    if (coordinatesAudience !== 'everyone' || !profile.coordinates?.trim()) {
        return profile;
    }
    const rounded = roundCoordinates(profile.coordinates, 2);
    return rounded ? { ...profile, coordinates: rounded } : profile;
}

export function hasPublicCardContent(
    profile: FrontendUserProfile | undefined,
    visibility: CardFieldVisibility | undefined,
    skills: Skill[] | undefined,
    ads: FrontendMyMarketProfile['ads'] | undefined,
    nowSecs: number = Math.floor(Date.now() / 1000),
): boolean {
    if (skills && skills.length > 0) {
        return true;
    }
    if (ads && ads.some((a) => a.published && a.expiresAt > nowSecs)) {
        return true;
    }
    if (!profile) {
        return false;
    }
    const isVis = (aud: FieldAudience | undefined) => aud === undefined || aud !== 'nobody';
    const hasName = Boolean(profile.firstName?.trim() || profile.lastName?.trim()) && isVis(visibility?.name);
    const hasOrg = Boolean(profile.organization?.trim()) && isVis(visibility?.organization);
    const hasCommunity = Boolean(profile.community?.trim()) && isVis(visibility?.community);
    const hasCity = Boolean(profile.address?.city?.trim() || profile.address?.zipCode?.trim() || profile.address?.country?.trim()) && isVis(visibility?.city);
    const hasStreet = Boolean(profile.address?.street?.trim()) && isVis(visibility?.street);
    const hasEmail = Boolean(profile.email?.trim()) && isVis(visibility?.email);
    const hasPhone = Boolean(profile.phone?.trim()) && isVis(visibility?.phone);
    const hasUrl = Boolean(profile.url?.trim()) && isVis(visibility?.url);
    const hasPicture = Boolean(profile.pictureUrl?.trim()) && isVis(visibility?.picture);
    const hasGender = isSpecifiedIsoGender(profile.gender) && isVis(visibility?.gender);
    const hasCoords = Boolean(profile.coordinates?.trim()) && isVis(visibility?.coordinates);

    return (
        hasName ||
        hasOrg ||
        hasCommunity ||
        hasCity ||
        hasStreet ||
        hasEmail ||
        hasPhone ||
        hasUrl ||
        hasPicture ||
        hasGender ||
        hasCoords
    );
}

interface UseProfileCardEditorParams {
    isOpen: boolean;
    myProfile: FrontendMyMarketProfile;
    onSave: (req: FrontendSaveMyMarketProfileRequest) => Promise<void>;
    onClose: () => void;
}

export function useProfileCardEditor({
    isOpen,
    myProfile,
    onSave,
    onClose,
}: UseProfileCardEditorParams) {
    const { t } = useTranslation();

    const [profile, setProfile] = useState<FrontendUserProfile>(myProfile.profile);
    const [visibility, setVisibility] = useState<CardFieldVisibility>(() =>
        clampStreetVisibility(myProfile.visibility),
    );
    const [skills, setSkills] = useState<Skill[]>(myProfile.skills || []);
    const [published, setPublished] = useState<boolean>(myProfile.published);
    const [wasOriginallyPublished, setWasOriginallyPublished] = useState<boolean>(myProfile.published);
    const [maxHops, setMaxHops] = useState<ReachHops>(() => normalizeReachHops(myProfile.maxHops));
    const [validityYears, setValidityYears] = useState<number>(myProfile.validityYears ?? 2);
    const [previewPerspective, setPreviewPerspective] = useState<'contact' | 'forwarded'>('contact');
    const [isSaving, setIsSaving] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const [coordPrecision, setCoordPrecision] = useState<CoordinatePrecision>(2);
    const [coordNotice, setCoordNotice] = useState<CoordNotice | null>(null);
    const [isLocating, setIsLocating] = useState(false);
    const [geoError, setGeoError] = useState<string | GeoLocationError | null>(null);
    const [pendingGeoSearch, setPendingGeoSearch] = useState<GeoPlacePendingState>({
        hasText: false,
        isSearching: false,
        query: '',
    });
    const [geoPendingError, setGeoPendingError] = useState<string | null>(null);
    const [geoExpandSignal, setGeoExpandSignal] = useState(0);
    const [geoFocusSignal, setGeoFocusSignal] = useState(0);
    const primaryOriginAnchorRef = useRef<PrimaryOriginAnchor | null>(null);
    const wasOpenRef = useRef(false);
    const loadedDidRef = useRef<string | null>(null);
    const coordsManuallyEditedRef = useRef(false);
    const coordsAutoSyncedFromGeoRef = useRef(false);
    const rawCoordinatesRef = useRef<string>('');
    const isSavingRef = useRef(false);
    const isMountedRef = useRef(true);
    const locateSeqRef = useRef(0);
    const locateAbortRef = useRef<AbortController | null>(null);

    const cancelPendingLocate = () => {
        locateSeqRef.current += 1;
        locateAbortRef.current?.abort();
        locateAbortRef.current = null;
        if (isMountedRef.current) {
            setIsLocating(false);
        }
    };

    useEffect(() => {
        isMountedRef.current = true;
        return () => {
            isMountedRef.current = false;
            locateSeqRef.current += 1;
            locateAbortRef.current?.abort();
            locateAbortRef.current = null;
        };
    }, []);

    // Synchronize initial state only on open transition or DID switch so background syncs do not wipe edits.
    useEffect(() => {
        if (!isOpen) {
            wasOpenRef.current = false;
            cancelPendingLocate();
            return;
        }
        const currentDid = myProfile.profile.id ?? null;
        if (wasOpenRef.current && loadedDidRef.current === currentDid) {
            return;
        }
        wasOpenRef.current = true;
        loadedDidRef.current = currentDid;
        const clampedVis = clampStreetVisibility(myProfile.visibility);
        const initialProfile = roundProfileCoordinatesIfPublic(
            {
                ...myProfile.profile,
                gender: normalizeProfileGender(myProfile.profile.gender) || undefined,
                geo: normalizeGeoList(myProfile.profile.geo),
            },
            clampedVis.coordinates,
        );
        const initialCoords = initialProfile.coordinates?.trim() || '';
        const initialGeoCenter = formatGeoCircleCenterCoords(initialProfile.geo?.[0]);
        const initialPrecision: CoordinatePrecision =
            clampedVis.coordinates === 'everyone'
                ? 2
                : inferCoordinatePrecision(initialProfile.coordinates);
        coordsManuallyEditedRef.current = false;
        coordsAutoSyncedFromGeoRef.current =
            !initialCoords || (Boolean(initialGeoCenter) && initialCoords === initialGeoCenter);
        rawCoordinatesRef.current = initialProfile.coordinates?.trim() || '';
        setProfile(initialProfile);
        setVisibility(clampedVis);
        setSkills(myProfile.skills || []);
        setPublished(myProfile.published);
        setWasOriginallyPublished(myProfile.published);
        setMaxHops(normalizeReachHops(myProfile.maxHops));
        setValidityYears(myProfile.validityYears ?? 2);
        setPreviewPerspective('contact');
        setCoordPrecision(initialPrecision);
        setCoordNotice(null);
        setGeoError(null);
        setError(null);
    }, [myProfile, isOpen]);

    const applyPreset = (presetId: CardPresetId) => {
        const nextVis = { ...CARD_VISIBILITY_PRESETS[presetId] };
        const hadFinerPrecision = coordPrecision > 2;
        setVisibility(nextVis);
        if (nextVis.coordinates === 'everyone') {
            setCoordPrecision(2);
            setCoordNotice(hadFinerPrecision && (rawCoordinatesRef.current || profile.coordinates?.trim()) ? 'presetResetToCoarse' : null);
            setProfile((prev) => {
                const source = rawCoordinatesRef.current || prev.coordinates || '';
                if (!source.trim()) return prev;
                const rounded = roundCoordinates(source, 2);
                return rounded ? { ...prev, coordinates: rounded } : prev;
            });
        } else {
            setCoordNotice(null);
        }
    };

    const updateVisibility = (key: keyof CardFieldVisibility, val: FieldAudience) => {
        const sanitizedVal: FieldAudience = key === 'street' && val === 'everyone' ? 'contacts' : val;
        setVisibility((prev) => ({ ...prev, [key]: sanitizedVal }));
        if (key === 'coordinates') {
            if (sanitizedVal === 'everyone') {
                setCoordPrecision(2);
                setCoordNotice((prev) => (prev === 'autoSwitchedToDirect' ? null : prev));
                setProfile((prev) => {
                    const source = rawCoordinatesRef.current || prev.coordinates || '';
                    if (!source.trim()) return prev;
                    const rounded = roundCoordinates(source, 2);
                    return rounded ? { ...prev, coordinates: rounded } : prev;
                });
            } else {
                setCoordNotice((prev) => (prev === 'presetResetToCoarse' ? null : prev));
            }
        }
    };

    // Cycle visibility: everyone -> contacts -> nobody -> everyone (street only cycles contacts <-> nobody).
    const cycleVisibility = (key: keyof CardFieldVisibility) => {
        const order: FieldAudience[] =
            key === 'street' ? ['contacts', 'nobody'] : ['everyone', 'contacts', 'nobody'];
        const idx = order.indexOf(visibility[key]);
        const nextIdx = idx === -1 ? 0 : (idx + 1) % order.length;
        updateVisibility(key, order[nextIdx]);
    };

    const handlePrecisionChange = (newPrecision: CoordinatePrecision) => {
        if (newPrecision > 2 && visibility.coordinates === 'everyone') {
            setVisibility((prev) => ({ ...prev, coordinates: 'contacts' }));
            setCoordNotice('autoSwitchedToDirect');
        } else {
            setCoordNotice(null);
        }
        setCoordPrecision(newPrecision);
        const source = rawCoordinatesRef.current || profile.coordinates || '';
        if (source.trim()) {
            const rounded = roundCoordinates(source, newPrecision);
            if (rounded) {
                setProfile((prev) => ({ ...prev, coordinates: rounded }));
            }
        }
    };

    const resolveCoordinatesWith = async (fetcher: (signal?: AbortSignal) => Promise<string>) => {
        const seq = ++locateSeqRef.current;
        locateAbortRef.current?.abort();
        const controller =
            typeof AbortController !== 'undefined' ? new AbortController() : null;
        locateAbortRef.current = controller;

        setIsLocating(true);
        setGeoError(null);
        const targetVisibility: FieldAudience = visibility.coordinates;
        const effectivePrecision: CoordinatePrecision =
            targetVisibility === 'everyone' ? 2 : coordPrecision;
        try {
            const rawCoords = await fetcher(controller?.signal);
            if (!isMountedRef.current || locateSeqRef.current !== seq) return;
            coordsManuallyEditedRef.current = true;
            coordsAutoSyncedFromGeoRef.current = false;
            rawCoordinatesRef.current = rawCoords;
            const rounded = roundCoordinates(rawCoords, effectivePrecision) || rawCoords;
            setProfile((prev) => ({ ...prev, coordinates: rounded }));
            if (targetVisibility === 'everyone') {
                setCoordPrecision(2);
            }
        } catch (err) {
            if (!isMountedRef.current || locateSeqRef.current !== seq || isAbortError(err)) return;
            setGeoError(isGeoLocationError(err) ? err : translateError(err, t));
        } finally {
            if (locateAbortRef.current === controller) {
                locateAbortRef.current = null;
            }
            if (isMountedRef.current && locateSeqRef.current === seq) {
                setIsLocating(false);
            }
        }
    };

    const handleGeoChange = (nextGeo: string[]) => {
        const normalized = normalizeGeoList(nextGeo);
        setProfile((prev) => {
            let nextCoords = prev.coordinates;
            if (
                !coordsManuallyEditedRef.current &&
                visibility.coordinates !== 'nobody' &&
                (coordsAutoSyncedFromGeoRef.current || !prev.coordinates?.trim())
            ) {
                nextCoords = normalized.length > 0 ? (formatGeoCircleCenterCoords(normalized[0]) ?? prev.coordinates) : undefined;
                rawCoordinatesRef.current = nextCoords || '';
                coordsAutoSyncedFromGeoRef.current = true;
            }
            return { ...prev, geo: normalized, coordinates: nextCoords };
        });
    };

    const handleCoordinatesChange = (nextCoords: string) => {
        cancelPendingLocate();
        coordsManuallyEditedRef.current = true;
        coordsAutoSyncedFromGeoRef.current = false;
        rawCoordinatesRef.current = nextCoords;
        setCoordNotice(null);
        setProfile((prev) => ({ ...prev, coordinates: nextCoords }));
    };

    const handleFetchGps = () => {
        const effectivePrecision: CoordinatePrecision =
            visibility.coordinates === 'everyone' ? 2 : coordPrecision;
        const mode = effectivePrecision >= 3 ? 'exact' : 'region';
        return resolveCoordinatesWith((signal) =>
            getCurrentLocation(6, { mode, ...(signal ? { signal } : {}) }),
        );
    };

    const handleGeocodeAddress = () => {
        const effectivePrecision: CoordinatePrecision =
            visibility.coordinates === 'everyone' ? 2 : coordPrecision;
        const addr = profile.address || {};
        if (effectivePrecision <= 2) {
            return resolveCoordinatesWith(() =>
                geocodeAddress(
                    { zipCode: addr.zipCode, city: addr.city, country: addr.country },
                    2,
                    { coarseOnly: true },
                ),
            );
        }
        return resolveCoordinatesWith(() => geocodeAddress(addr, 6, { coarseOnly: false }));
    };

    const handleHideCityAndZip = () => updateVisibility('city', 'nobody');

    const handleAvatarFile = async (file: File) => {
        try {
            const webpDataUri = await compressAvatarToWebpDataUri(file);
            setProfile((prev) => ({ ...prev, pictureUrl: webpDataUri }));
        } catch (err) {
            setError(translateError(err, t));
        }
    };

    const handleAddSkill = () => {
        if (skills.length >= MAX_SKILLS_PER_CARD) return;
        setSkills([...skills, { title: '', text: '', pricing: '', isRemote: false }]);
    };

    const handleRemoveSkill = (index: number) => {
        setSkills(skills.filter((_, i) => i !== index));
    };

    const handleMoveSkill = (index: number, direction: 'up' | 'down') => {
        const target = direction === 'up' ? index - 1 : index + 1;
        if (target < 0 || target >= skills.length) return;
        const copy = [...skills];
        const [removed] = copy.splice(index, 1);
        copy.splice(target, 0, removed);
        setSkills(copy);
    };

    const handleSkillChange = <K extends keyof Skill>(index: number, field: K, value: Skill[K]) => {
        setSkills(skills.map((s, i) => (i === index ? { ...s, [field]: value } : s)));
    };

    const handlePendingGeoSearchChange = useCallback((pending: GeoPlacePendingState) => {
        setPendingGeoSearch(pending);
        if (!pending.hasText && !pending.isSearching) {
            setGeoPendingError(null);
        }
    }, []);

    const handlePrimaryOriginAnchorChange = useCallback((anchor: PrimaryOriginAnchor | null) => {
        primaryOriginAnchorRef.current = anchor;
    }, []);

    const handleSubmit = async (e?: React.FormEvent) => {
        e?.preventDefault();
        if (isSavingRef.current) return;
        setError(null);
        setGeoPendingError(null);

        if (pendingGeoSearch.isSearching || pendingGeoSearch.hasText) {
            const msg = pendingGeoSearch.isSearching
                ? t(
                      'profile.geo.pendingSearchInProgressError',
                      'Ortssuche läuft noch — kurz warten oder mit X abbrechen.',
                  )
                : t(
                      'profile.geo.pendingSearchSaveError',
                      'Eingabe noch nicht übernommen — „Ort suchen“ oder „Aktuellen Standort“ wählen, oder Feld leeren.',
                  );
            setError(msg);
            setGeoPendingError(msg);
            setGeoExpandSignal((s) => s + 1);
            setGeoFocusSignal((s) => s + 1);
            return;
        }

        for (const s of skills) {
            if (!s.title.trim()) {
                setError(t('marketplace.errorSkillTitleRequired', 'Jede Fähigkeit benötigt einen Titel'));
                return;
            }
            if (s.title.trim().length > MAX_SKILL_TITLE_CHARS) {
                setError(t('marketplace.errorSkillTitleTooLong', 'Titel einer Fähigkeit darf maximal 60 Zeichen lang sein'));
                return;
            }
            if (s.text && s.text.trim().length > MAX_SKILL_TEXT_CHARS) {
                setError(t('marketplace.errorSkillTextTooLong', 'Beschreibung darf maximal 400 Zeichen lang sein'));
                return;
            }
            if (s.pricing && s.pricing.trim().length > MAX_SKILL_PRICING_CHARS) {
                setError(t('marketplace.errorPricingTooLong', 'Maximal {{max}} Zeichen erlaubt', { max: MAX_SKILL_PRICING_CHARS }));
                return;
            }
        }

        isSavingRef.current = true;
        setIsSaving(true);
        try {
            let finalProfile: FrontendUserProfile = { ...profile };
            const finalVisibility = clampStreetVisibility(visibility);
            const finalGeo = normalizeGeoList(finalProfile.geo);

            // Sync auto-managed marketplace coordinates only from the already-jittered geo circle center
            // (never unjittered, never silent network Nominatim call on save, cleared when geo is removed).
            if (
                !coordsManuallyEditedRef.current &&
                finalVisibility.coordinates !== 'nobody' &&
                (coordsAutoSyncedFromGeoRef.current || !finalProfile.coordinates?.trim())
            ) {
                finalProfile = {
                    ...finalProfile,
                    coordinates: finalGeo.length > 0 ? formatGeoCircleCenterCoords(finalGeo[0]) : undefined,
                };
            }

            if (published && !hasPublicCardContent(finalProfile, finalVisibility, skills, myProfile.ads)) {
                setError(
                    t(
                        'error.market.emptyCard',
                        'Bitte trage zuerst mindestens ein sichtbares Profilfeld, eine Fähigkeit oder ein aktives Inserat ein, bevor du die Visitenkarte veröffentlichst.',
                    ),
                );
                return;
            }

            finalProfile = roundProfileCoordinatesIfPublic(finalProfile, finalVisibility.coordinates);
            finalProfile = {
                ...finalProfile,
                gender: normalizeProfileGender(finalProfile.gender) || undefined,
                geo: finalGeo,
            };

            await onSave({
                profile: finalProfile,
                visibility: finalVisibility,
                skills: skills.map((s) => ({
                    title: s.title.trim(),
                    text: s.text?.trim() || undefined,
                    pricing: s.pricing?.trim() || undefined,
                    isRemote: s.isRemote ?? false,
                })),
                maxHops,
                validityYears,
                allowInquiries: myProfile.allowInquiries,
                published,
            });
            // Seed strictly local marketplace search origin once (never on Cancel, never overwriting existing).
            const savedProfileId = myProfile.profile.id ?? finalProfile.id;
            const primaryAnchor = primaryOriginAnchorRef.current;
            if (savedProfileId && primaryAnchor && finalGeo.length > 0 && !loadMarketSearchOrigin(savedProfileId)) {
                const resolvedLabel =
                    primaryAnchor.source === 'gps'
                        ? resolveSearchOriginLabelFromGps(primaryAnchor.lat, primaryAnchor.lon)
                        : primaryAnchor.label;
                saveMarketSearchOrigin(savedProfileId, {
                    lat: primaryAnchor.lat,
                    lon: primaryAnchor.lon,
                    ...(resolvedLabel ? { label: resolvedLabel } : {}),
                    source: 'card',
                });
            }
            onClose();
        } catch (err) {
            setError(translateError(err, t));
        } finally {
            isSavingRef.current = false;
            setIsSaving(false);
        }
    };

    return {
        profile,
        setProfile,
        visibility,
        skills,
        published,
        setPublished,
        wasOriginallyPublished,
        maxHops,
        setMaxHops,
        validityYears,
        setValidityYears,
        previewPerspective,
        setPreviewPerspective,
        isSaving,
        error,
        coordPrecision,
        coordNotice,
        isLocating,
        geoError,
        geoPendingError,
        geoExpandSignal,
        geoFocusSignal,
        applyPreset,
        cycleVisibility,
        handlePrecisionChange,
        handleGeoChange,
        handlePendingGeoSearchChange,
        handlePrimaryOriginAnchorChange,
        handleCoordinatesChange,
        handleFetchGps,
        handleGeocodeAddress,
        handleHideCityAndZip,
        handleAvatarFile,
        handleAddSkill,
        handleRemoveSkill,
        handleMoveSkill,
        handleSkillChange,
        handleSubmit,
    };
}
