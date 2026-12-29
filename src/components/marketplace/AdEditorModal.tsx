// src/components/marketplace/AdEditorModal.tsx
import React, { useState, useEffect, useMemo, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { Tag, HandHeart, Search, Calendar, Upload, Trash2 } from 'lucide-react';
import { AD_CATEGORIES, AD_CATEGORY_LABEL_KEYS, Ad, AdCategory, AdKind, FrontendAdInput, FrontendMyAd } from '../../types';
import { ModalShell } from '../ui/ModalShell';
import { InquiriesDisabledBanner } from './InquiriesDisabledBanner';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { DatePickerInput } from '../ui/DatePickerInput';
import { SegmentedTabs } from '../ui/SegmentedTabs';
import { Advanced } from '../ui/Advanced';
import { AdvancedDisclosure } from '../ui/AdvancedDisclosure';
import { marketService } from '../../services/marketService';
import { openOwnProfileEditor } from '../../utils/syncEvents';
import { compressAdImageToWebpDataUri } from '../../utils/imageCompression';
import { translateError } from '../../utils/errorHelper';
import {
    MAX_ADS_PER_CARD,
    MAX_AD_TEXT_CHARS,
    MAX_EVENT_LOCATION_CHARS,
    MAX_IMAGES_PER_AD,
    offsetDaysDateInputValue,
    parseEventInputsToTimestamp,
    toEventDateInputValue,
    toEventTimeInputValue,
} from '../../utils/adEventFormat';
import { looksLikeMapUrl, normalizeCoordinates } from '../../utils/geoUtils';
import { EventLocationFields } from './EventLocationFields';
import { isFreePricingLabel } from '../../utils/adPricing';
import { useStandardUnits } from '../../hooks/useStandardUnits';

type PriceMode = 'none' | 'free' | 'negotiable' | 'standard' | 'freetext';

const parsePricingPreset = (
    raw?: string | null,
    knownStandardNames: string[] = [],
): { mode: PriceMode; amount: string; customText: string; standardName: string } => {
    const fallbackStd = knownStandardNames[0] || 'FreeTaler';
    const trimmed = (raw || '').trim();
    if (!trimmed) return { mode: 'none', amount: '', customText: '', standardName: fallbackStd };
    if (isFreePricingLabel(trimmed)) {
        return { mode: 'free', amount: '', customText: '', standardName: fallbackStd };
    }
    const lower = trimmed.toLowerCase();
    if (
        lower === 'vb' ||
        lower === 'verhandlungsbasis' ||
        lower === 'negotiable' ||
        lower === 'a convenir' ||
        lower === 'trattabile'
    ) {
        return { mode: 'negotiable', amount: '', customText: '', standardName: fallbackStd };
    }
    const candidates = Array.from(new Set([...knownStandardNames, 'FreeTaler'])).sort(
        (a, b) => b.length - a.length,
    );
    for (const stdName of candidates) {
        const escaped = stdName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
        const re = new RegExp(`^([0-9]+(?:[.,][0-9]+)?)\\s*${escaped}$`, 'i');
        const match = trimmed.match(re);
        if (match) {
            return { mode: 'standard', amount: match[1], customText: '', standardName: stdName };
        }
    }
    return { mode: 'freetext', amount: '', customText: trimmed, standardName: fallbackStd };
};

export interface AdEditorModalProps {
    isOpen: boolean;
    onClose: () => void;
    editingAd?: Ad | FrontendMyAd | null;
    activeAdsCount?: number;
    maxAds?: number;
    allowInquiries?: boolean;
    onEnableInquiries?: () => Promise<void>;
    onSave: (input: FrontendAdInput) => Promise<void>;
    ownerDid?: string;
    mediaMaxBytes?: number;
    mediaMaxCount?: number;
    mediaUsedCount?: number;
    cardPublished?: boolean;
    onOpenProfileEditor?: () => void;
}

export const AdEditorModal: React.FC<AdEditorModalProps> = ({
    isOpen,
    onClose,
    editingAd,
    activeAdsCount,
    maxAds = MAX_ADS_PER_CARD,
    allowInquiries: allowInquiriesProp,
    onEnableInquiries,
    onSave,
    ownerDid,
    mediaMaxBytes,
    mediaMaxCount,
    mediaUsedCount,
    cardPublished = true,
    onOpenProfileEditor,
}) => {
    const { t } = useTranslation();

    const targetAd = editingAd ?? null;
    const isEditMode = !!targetAd;
    const isLimitReached = !isEditMode && activeAdsCount !== undefined && activeAdsCount >= maxAds;

    const [kind, setKind] = useState<AdKind>('offer');
    const [category, setCategory] = useState<AdCategory>('other');
    const [title, setTitle] = useState('');
    const { standards: installedStandards } = useStandardUnits();
    const availablePriceStandards = useMemo(
        () =>
            Array.from(
                new Set(installedStandards.map((s) => s.name || s.displayName).filter(Boolean)),
            ),
        [installedStandards],
    );
    const priceStandardOptions =
        availablePriceStandards.length > 0 ? availablePriceStandards : ['FreeTaler'];
    const hasUserEditedPriceRef = useRef(false);
    const [text, setText] = useState('');
    const [pricing, setPricing] = useState('');
    const [priceMode, setPriceMode] = useState<PriceMode>('none');
    const [priceAmount, setPriceAmount] = useState('');
    const [priceStandardName, setPriceStandardName] = useState('FreeTaler');
    const [durationDays, setDurationDays] = useState<number>(90);
    const [eventDate, setEventDate] = useState('');
    const [eventTime, setEventTime] = useState('');
    const [eventLocation, setEventLocation] = useState('');
    const [eventCoordinates, setEventCoordinates] = useState('');
    const [eventCoordsOpen, setEventCoordsOpen] = useState(false);
    const [isRemote, setIsRemote] = useState<boolean>(false);
    const [publishNow, setPublishNow] = useState<boolean>(false);
    const [isSaving, setIsSaving] = useState(false);
    const [isCompressingImage, setIsCompressingImage] = useState(false);
    const [error, setError] = useState<string | null>(null);

    type ImageSlot = {
        id: string;
        previewUri: string | null;
        existingToken?: string;
        newDataUri?: string;
    };
    const [imageSlots, setImageSlots] = useState<ImageSlot[]>([]);
    const [imagesDirty, setImagesDirty] = useState(false);
    const slotIdSeqRef = useRef(0);
    const fileInputRef = useRef<HTMLInputElement | null>(null);
    const errorBannerRef = useRef<HTMLDivElement | null>(null);
    const sessionSeqRef = useRef(0);
    const imageOpSeqRef = useRef(0);
    const prevSessionKeyRef = useRef<string | null>(null);

    useEffect(() => {
        if (error) {
            errorBannerRef.current?.scrollIntoView?.({ behavior: 'smooth', block: 'nearest' });
        }
    }, [error]);

    const sessionKey = isOpen ? (targetAd ? `edit:${targetAd.id}` : 'create') : null;

    useEffect(() => {
        if (sessionKey === prevSessionKeyRef.current) return;
        prevSessionKeyRef.current = sessionKey;

        sessionSeqRef.current += 1;
        const opSeq = ++imageOpSeqRef.current;

        if (fileInputRef.current) {
            fileInputRef.current.value = '';
        }
        setIsSaving(false);
        setIsCompressingImage(false);
        setError(null);
        setImagesDirty(false);
        setImageSlots([]);
        void opSeq;

        if (isOpen && targetAd) {
            const parsed = parsePricingPreset(targetAd.pricing, availablePriceStandards);
            setPriceStandardName(parsed.standardName);
            setKind(targetAd.kind);
            setCategory(targetAd.category ?? 'other');
            setTitle(targetAd.title);
            setText(targetAd.text || '');
            setPricing(targetAd.pricing || '');
            setPriceMode(parsed.mode);
            setPriceAmount(parsed.amount);
            setDurationDays(90);
            if (targetAd.kind === 'event' && targetAd.eventAt) {
                setEventDate(toEventDateInputValue(targetAd.eventAt, targetAd.eventAllDay));
                setEventTime(toEventTimeInputValue(targetAd.eventAt, targetAd.eventAllDay));
                setEventLocation(targetAd.eventLocation || '');
                setEventCoordinates(targetAd.eventCoordinates || '');
                setEventCoordsOpen(Boolean(targetAd.eventCoordinates));
            } else {
                setEventDate('');
                setEventTime('');
                setEventLocation('');
                setEventCoordinates('');
                setEventCoordsOpen(false);
            }
            setIsRemote(targetAd.isRemote ?? false);

            const existingTokens = [
                ...(targetAd.imageToken ? [targetAd.imageToken] : []),
                ...(targetAd.extraImageTokens ?? []),
            ].slice(0, MAX_IMAGES_PER_AD);
            if (existingTokens.length > 0) {
                const loadSession = sessionSeqRef.current;
                const initialSlots: ImageSlot[] = existingTokens.map((tok) => ({
                    id: `slot-${++slotIdSeqRef.current}`,
                    previewUri: null,
                    existingToken: tok,
                }));
                setImageSlots(initialSlots);
                existingTokens.forEach((tok) => {
                    marketService
                        .getAdImage(ownerDid || '', tok)
                        .then((uri) => {
                            if (sessionSeqRef.current !== loadSession) return;
                            setImageSlots((prev) =>
                                prev.map((s) => (s.existingToken === tok ? { ...s, previewUri: uri } : s)),
                            );
                        })
                        .catch(() => {
                            if (sessionSeqRef.current !== loadSession) return;
                            setImageSlots((prev) =>
                                prev.map((s) => (s.existingToken === tok ? { ...s, previewUri: null } : s)),
                            );
                        });
                });
            }
        } else {
            setKind('offer');
            setCategory('other');
            setTitle('');
            setText('');
            setPricing('');
            setPriceMode('none');
            setPriceAmount('');
            setDurationDays(90);
            setEventDate('');
            setEventTime('');
            setEventLocation('');
            setEventCoordinates('');
            setEventCoordsOpen(false);
            setIsRemote(false);
        }
        hasUserEditedPriceRef.current = false;
        setPublishNow(!targetAd && Boolean(cardPublished && !isLimitReached));
    }, [sessionKey, isOpen, targetAd, ownerDid, cardPublished, isLimitReached]);

    useEffect(() => {
        if (
            !isOpen ||
            !targetAd ||
            hasUserEditedPriceRef.current ||
            priceMode !== 'freetext' ||
            availablePriceStandards.length === 0
        ) {
            return;
        }
        const parsed = parsePricingPreset(targetAd.pricing, availablePriceStandards);
        if (parsed.mode === 'standard') {
            setPriceMode('standard');
            setPriceAmount(parsed.amount);
            setPriceStandardName(parsed.standardName);
        }
    }, [isOpen, targetAd, priceMode, availablePriceStandards]);

    const handleImageFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
        const files = Array.from(e.target.files ?? []);
        if (files.length === 0) return;
        const remaining = MAX_IMAGES_PER_AD - imageSlots.length;
        if (remaining <= 0) {
            e.target.value = '';
            return;
        }
        const opSeq = ++imageOpSeqRef.current;
        setIsCompressingImage(true);
        try {
            const maxBytes = mediaMaxBytes || 102400;
            const toProcess = files.slice(0, remaining);
            const addedSlots: ImageSlot[] = [];
            for (const file of toProcess) {
                const webpDataUri = await compressAdImageToWebpDataUri(file, maxBytes);
                if (imageOpSeqRef.current !== opSeq) return;
                addedSlots.push({
                    id: `slot-${++slotIdSeqRef.current}`,
                    previewUri: webpDataUri,
                    newDataUri: webpDataUri,
                });
            }
            setImageSlots((prev) => [...prev, ...addedSlots].slice(0, MAX_IMAGES_PER_AD));
            setImagesDirty(true);
        } catch (err) {
            if (imageOpSeqRef.current !== opSeq) return;
            setError(err instanceof Error ? err.message : String(err));
        } finally {
            e.target.value = '';
            if (imageOpSeqRef.current === opSeq) {
                setIsCompressingImage(false);
            }
        }
    };

    const handleRemoveImageAt = (index: number) => {
        imageOpSeqRef.current += 1;
        setIsCompressingImage(false);
        setImageSlots((prev) => prev.filter((_, i) => i !== index));
        setImagesDirty(true);
        if (fileInputRef.current) {
            fileInputRef.current.value = '';
        }
    };

    const titleCharCount = title.trim().length;
    const textCharCount = text.trim().length;
    const pricingCharCount = pricing.trim().length;

    const saveAd = async (): Promise<boolean> => {
        setError(null);

        const trimmedTitle = title.trim();
        if (!trimmedTitle) {
            setError(t('marketplace.errorTitleRequired', 'Titel ist erforderlich'));
            return false;
        }
        if (trimmedTitle.length > 80) {
            setError(t('marketplace.errorTitleTooLong', 'Maximal {{max}} Zeichen erlaubt', { max: 80 }));
            return false;
        }
        if (text.trim().length > MAX_AD_TEXT_CHARS) {
            setError(
                t('marketplace.errorTextTooLong', 'Maximal {{max}} Zeichen erlaubt', {
                    max: MAX_AD_TEXT_CHARS,
                }),
            );
            return false;
        }
        if (pricing.trim().length > 40) {
            setError(t('marketplace.errorPricingTooLong', 'Maximal {{max}} Zeichen erlaubt', { max: 40 }));
            return false;
        }

        let eventFields:
            | {
                  eventAt?: number;
                  eventAllDay?: boolean;
                  eventLocation?: string;
                  eventCoordinates?: string;
              }
            | undefined;
        if (kind === 'event') {
            const parsedEvent = parseEventInputsToTimestamp(eventDate, eventTime);
            if (!parsedEvent) {
                setError(t('marketplace.errorEventDateRequired', 'Bitte wähle ein gültiges Termindatum.'));
                return false;
            }
            const nowSecs = Math.floor(Date.now() / 1000);
            const maxEventSecs = nowSecs + 180 * 86_400;
            if (parsedEvent.eventAt > maxEventSecs) {
                setError(t('marketplace.errorEventDateTooFar', 'Der Termin darf maximal 180 Tage in der Zukunft liegen.'));
                return false;
            }
            const isUnchangedEventTimestamp =
                isEditMode &&
                targetAd?.kind === 'event' &&
                targetAd.eventAt === parsedEvent.eventAt &&
                Boolean(targetAd.eventAllDay) === parsedEvent.eventAllDay;
            const effectiveExpiry = parsedEvent.eventAllDay
                ? parsedEvent.eventAt + 64_800
                : isUnchangedEventTimestamp
                    ? parsedEvent.eventAt + 6 * 3_600
                    : parsedEvent.eventAt;
            if (effectiveExpiry <= nowSecs) {
                setError(t('marketplace.errorEventDatePast', 'Der Termin muss in der Zukunft liegen.'));
                return false;
            }
            eventFields = {
                eventAt: parsedEvent.eventAt,
                eventAllDay: parsedEvent.eventAllDay,
            };
            if (!isRemote) {
                const trimmedLocation = eventLocation.trim();
                if (trimmedLocation.length > MAX_EVENT_LOCATION_CHARS) {
                    setError(
                        t('marketplace.errorEventLocationTooLong', 'Maximal {{max}} Zeichen erlaubt', {
                            max: MAX_EVENT_LOCATION_CHARS,
                        }),
                    );
                    return false;
                }
                if (trimmedLocation) {
                    eventFields.eventLocation = trimmedLocation;
                }
                const trimmedCoords = eventCoordinates.trim();
                if (trimmedCoords) {
                    const normalized = normalizeCoordinates(trimmedCoords);
                    if (!normalized) {
                        setEventCoordsOpen(true);
                        setError(
                            looksLikeMapUrl(trimmedCoords)
                                ? t(
                                      'marketplace.adEventCoordsShortLinkHint',
                                      'In diesem Link stehen keine Koordinaten. Öffne ihn kurz im Browser und kopiere den vollständigen Link – oder tippe die Koordinaten direkt ein.',
                                  )
                                : t(
                                      'marketplace.adEventCoordsInvalidHint',
                                      'Format: Breitengrad, Längengrad (z. B. 48.14, 11.58) oder vollständiger Karten-Link.',
                                  ),
                        );
                        return false;
                    }
                    eventFields.eventCoordinates = normalized;
                }
            }
        }

        const mediaPayload: Pick<FrontendAdInput, 'imageWebpDataUri' | 'extraImages'> = {};
        if (imagesDirty) {
            const serializeSlot = (slot: ImageSlot): string | null =>
                slot.newDataUri ?? slot.existingToken ?? null;
            if (imageSlots.length === 0) {
                mediaPayload.imageWebpDataUri = null;
                mediaPayload.extraImages = [];
            } else {
                const first = imageSlots[0];
                const rest = imageSlots
                    .slice(1)
                    .map(serializeSlot)
                    .filter((v): v is string => v !== null);
                if (first.newDataUri) {
                    mediaPayload.imageWebpDataUri = first.newDataUri;
                    mediaPayload.extraImages = rest;
                } else if (first.existingToken && first.existingToken === targetAd?.imageToken) {
                    mediaPayload.extraImages = rest;
                } else {
                    // Cover was removed and an existing extra image is promoted to cover by the backend.
                    mediaPayload.imageWebpDataUri = null;
                    mediaPayload.extraImages = imageSlots
                        .map(serializeSlot)
                        .filter((v): v is string => v !== null);
                }
            }
        }

        const submitSession = sessionSeqRef.current;
        const shouldPublishOnCreate = !isEditMode && publishNow && cardPublished && !isLimitReached;
        setIsSaving(true);
        try {
            await onSave({
                id: targetAd?.id,
                kind,
                category,
                title: trimmedTitle,
                text: text.trim() || undefined,
                pricing: pricing.trim() || undefined,
                durationDays,
                allowInquiries: targetAd ? (allowInquiriesProp ?? targetAd.allowInquiries) : (allowInquiriesProp ?? true),
                isRemote,
                ...(!isEditMode ? { published: shouldPublishOnCreate } : {}),
                ...(eventFields ?? {}),
                ...mediaPayload,
            });
            return sessionSeqRef.current === submitSession;
        } catch (err) {
            if (sessionSeqRef.current === submitSession) {
                setError(translateError(err, t));
            }
            return false;
        } finally {
            if (sessionSeqRef.current === submitSession) {
                setIsSaving(false);
            }
        }
    };

    const handleSubmit = async (e: React.FormEvent) => {
        e.preventDefault();
        const submitSession = sessionSeqRef.current;
        const ok = await saveAd();
        if (ok && sessionSeqRef.current === submitSession) {
            onClose();
        }
    };

    const handleOpenProfileToPublish = async () => {
        if (isSaving || isCompressingImage) return;
        const submitSession = sessionSeqRef.current;
        const triggerOpen = () => {
            if (onOpenProfileEditor) {
                onOpenProfileEditor();
            } else {
                onClose();
                openOwnProfileEditor({ expandSharing: true });
            }
        };
        if (title.trim().length > 0) {
            const ok = await saveAd();
            if (!ok || sessionSeqRef.current !== submitSession) return;
        }
        triggerOpen();
    };

    const formatExpiryDate = (timestampSecs: number) => {
        return new Date(timestampSecs * 1000).toLocaleDateString();
    };

    return (
        <ModalShell
            isOpen={isOpen}
            onClose={onClose}
            maxWidth="md"
            title={
                <div className="flex items-center gap-2.5">
                    <div className="w-9 h-9 rounded-xl bg-theme-primary/10 text-theme-primary flex items-center justify-center">
                        <Tag size={18} />
                    </div>
                    <div>
                        <h2 className="text-base font-bold text-theme-secondary">
                            {isEditMode
                                ? t('marketplace.editAdTitle', 'Inserat bearbeiten')
                                : t('marketplace.createAdTitle', 'Inserat aufgeben')}
                        </h2>
                        <p className="text-xs text-theme-light">
                            {t('marketplace.adModalSubtitle', 'Befristeter Eintrag auf der Pinnwand')}
                        </p>
                    </div>
                </div>
            }
        >
            <form onSubmit={handleSubmit} className="space-y-5 pt-2">
                {isLimitReached && (
                    <div className="text-xs p-3 rounded-xl bg-amber-50 text-amber-800 border border-amber-200">
                        {t('marketplace.adLimitReached', 'Du hast das Limit von {{limit}} aktiven Inseraten erreicht. Bitte lösche oder lasse ein altes Inserat auslaufen.', { limit: maxAds })}
                    </div>
                )}

                {error && (
                    <div
                        ref={errorBannerRef}
                        role="alert"
                        className="text-xs p-3 rounded-xl bg-rose-50 text-rose-800 border border-rose-200 font-medium"
                    >
                        {error}
                    </div>
                )}

                {allowInquiriesProp === false && (
                    <InquiriesDisabledBanner
                        onEnableInquiries={onEnableInquiries}
                        testId="ad-editor-inquiries-disabled-banner"
                    />
                )}

                {/* 1. Kind selection: three tiles */}
                <div className="space-y-1.5">
                    <label className="text-[11px] font-black text-theme-light uppercase tracking-wider block">
                        {t('marketplace.adKindLabel', 'Art des Inserats')}
                    </label>
                    <div className="grid grid-cols-3 gap-2">
                        <button
                            type="button"
                            onClick={() => setKind('offer')}
                            className={`px-2 py-2 sm:p-2.5 rounded-2xl border transition-all flex flex-col items-center text-center sm:flex-row sm:items-start sm:text-left gap-1.5 sm:gap-2 min-w-0 ${
                                kind === 'offer'
                                    ? 'bg-emerald-50/70 border-emerald-400 text-emerald-950 ring-2 ring-emerald-500/20'
                                    : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/30'
                            }`}
                            data-testid="ad-kind-offer-btn"
                        >
                            <div className={`p-1.5 rounded-lg shrink-0 ${kind === 'offer' ? 'bg-emerald-200/60 text-emerald-800' : 'bg-bg-app text-theme-light'}`}>
                                <HandHeart size={16} />
                            </div>
                            <div className="min-w-0 w-full sm:flex-1">
                                <div className="text-xs font-bold truncate">{t('marketplace.adKindOffer', 'Angebot')}</div>
                                <div className="hidden sm:block text-[10px] text-theme-light mt-0.5 leading-snug break-words">
                                    {t('marketplace.adKindOfferDesc', 'Etwas anbieten, helfen oder teilen')}
                                </div>
                            </div>
                        </button>

                        <button
                            type="button"
                            onClick={() => setKind('request')}
                            className={`px-2 py-2 sm:p-2.5 rounded-2xl border transition-all flex flex-col items-center text-center sm:flex-row sm:items-start sm:text-left gap-1.5 sm:gap-2 min-w-0 ${
                                kind === 'request'
                                    ? 'bg-sky-50/70 border-sky-400 text-sky-950 ring-2 ring-sky-500/20'
                                    : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/30'
                            }`}
                            data-testid="ad-kind-request-btn"
                        >
                            <div className={`p-1.5 rounded-lg shrink-0 ${kind === 'request' ? 'bg-sky-200/60 text-sky-800' : 'bg-bg-app text-theme-light'}`}>
                                <Search size={16} />
                            </div>
                            <div className="min-w-0 w-full sm:flex-1">
                                <div className="text-xs font-bold truncate">{t('marketplace.adKindRequest', 'Gesuch')}</div>
                                <div className="hidden sm:block text-[10px] text-theme-light mt-0.5 leading-snug break-words">
                                    {t('marketplace.adKindRequestDesc', 'Hilfe, Werkzeug oder Rat suchen')}
                                </div>
                            </div>
                        </button>

                        <button
                            type="button"
                            onClick={() => setKind('event')}
                            className={`px-2 py-2 sm:p-2.5 rounded-2xl border transition-all flex flex-col items-center text-center sm:flex-row sm:items-start sm:text-left gap-1.5 sm:gap-2 min-w-0 ${
                                kind === 'event'
                                    ? 'bg-violet-50/70 border-violet-400 text-violet-950 ring-2 ring-violet-500/20'
                                    : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/30'
                            }`}
                            data-testid="ad-kind-event-btn"
                        >
                            <div className={`p-1.5 rounded-lg shrink-0 ${kind === 'event' ? 'bg-violet-200/60 text-violet-800' : 'bg-bg-app text-theme-light'}`}>
                                <Calendar size={16} />
                            </div>
                            <div className="min-w-0 w-full sm:flex-1">
                                <div className="text-xs font-bold truncate">{t('marketplace.adKindEvent', 'Termin')}</div>
                                <div className="hidden sm:block text-[10px] text-theme-light mt-0.5 leading-snug break-words">
                                    {t('marketplace.adKindEventDesc', 'Treffen, Markt oder Veranstaltung')}
                                </div>
                            </div>
                        </button>
                    </div>
                </div>

                {/* 1a. Category selection */}
                <div className="space-y-1.5">
                    <label
                        htmlFor="ad-category-select"
                        className="text-[11px] font-black text-theme-light uppercase tracking-wider block"
                    >
                        {t('marketplace.adCategoryLabel', 'Kategorie')}
                    </label>
                    <select
                        id="ad-category-select"
                        value={category}
                        onChange={(e) => setCategory(e.target.value as AdCategory)}
                        data-testid="ad-category-select"
                        className="w-full px-3 py-2 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer"
                    >
                        {AD_CATEGORIES.map((cat) => (
                            <option key={cat} value={cat}>
                                {t(AD_CATEGORY_LABEL_KEYS[cat])}
                            </option>
                        ))}
                    </select>
                </div>

                {/* 1b. Event date & optional time */}
                {kind === 'event' && (
                    <div className="p-3.5 rounded-2xl bg-violet-50/40 border border-violet-200/80 space-y-2.5">
                        <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                            <div className="space-y-1">
                                <label
                                    htmlFor="ad-event-date"
                                    className="text-[11px] font-black text-theme-light uppercase tracking-wider block"
                                >
                                    {t('marketplace.adEventDateLabel', 'Datum')}
                                </label>
                                <DatePickerInput
                                    id="ad-event-date"
                                    value={eventDate}
                                    min={offsetDaysDateInputValue(0)}
                                    max={offsetDaysDateInputValue(180)}
                                    onChange={setEventDate}
                                    required
                                    data-testid="ad-event-date-input"
                                />
                            </div>
                            <div className="space-y-1">
                                <label
                                    htmlFor="ad-event-time"
                                    className="text-[11px] font-black text-theme-light uppercase tracking-wider block"
                                >
                                    {t('marketplace.adEventTimeLabel', 'Uhrzeit (optional)')}
                                </label>
                                <Input
                                    id="ad-event-time"
                                    type="time"
                                    value={eventTime}
                                    onChange={(e) => setEventTime(e.target.value)}
                                    data-testid="ad-event-time-input"
                                />
                            </div>
                        </div>
                        <p className="text-[11px] text-theme-light leading-snug">
                            {t('marketplace.adEventAutoExpiryHint', 'Der Termin wird nach dem Veranstaltungstag automatisch von der Pinnwand entfernt.')}
                        </p>
                        <EventLocationFields
                            eventLocation={eventLocation}
                            eventCoordinates={eventCoordinates}
                            isRemote={isRemote}
                            coordsOpen={eventCoordsOpen}
                            onLocationChange={setEventLocation}
                            onCoordinatesChange={setEventCoordinates}
                            onToggleCoordsOpen={() => setEventCoordsOpen((prev) => !prev)}
                        />
                    </div>
                )}

                {/* 2. Title with counter */}
                <div className="space-y-1.5">
                    <div className="flex items-center justify-between">
                        <label className="text-[11px] font-black text-theme-light uppercase tracking-wider block">
                            {t('marketplace.adTitleLabel', 'Titel')}
                        </label>
                        <span className={`text-[10px] ${titleCharCount > 80 ? 'text-rose-600 font-bold' : 'text-theme-light'}`}>
                            {titleCharCount} / 80
                        </span>
                    </div>
                    <Input
                        value={title}
                        onChange={(e) => setTitle(e.target.value)}
                        placeholder={kind === 'offer'
                            ? t('marketplace.adTitlePlaceholderOffer', 'z. B. Brennholz, Fahrrad-Hilfe')
                            : kind === 'request'
                                ? t('marketplace.adTitlePlaceholderRequest', 'z. B. Suche Leiter für Samstag')
                                : t('marketplace.adTitlePlaceholderEvent', 'z. B. Tausch-Stammtisch im Café')}
                        maxLength={80}
                        required
                        data-testid="ad-title-input"
                    />
                </div>

                {/* 3. Text with counter */}
                <div className="space-y-1.5">
                    <div className="flex items-center justify-between">
                        <label className="text-[11px] font-black text-theme-light uppercase tracking-wider block">
                            {t('marketplace.adTextLabel', 'Beschreibung (optional)')}
                        </label>
                        <span className={`text-[10px] ${textCharCount > MAX_AD_TEXT_CHARS ? 'text-rose-600 font-bold' : 'text-theme-light'}`}>
                            {textCharCount} / {MAX_AD_TEXT_CHARS}
                        </span>
                    </div>
                    <textarea
                        value={text}
                        onChange={(e) => setText(e.target.value)}
                        placeholder={t('marketplace.adTextPlaceholder', 'Beschreibe kurz und verständlich, worum es geht...')}
                        className="w-full bg-white border border-theme-subtle rounded-2xl px-4 py-3 text-xs font-medium text-theme-secondary focus:ring-2 focus:ring-theme-primary/10 outline-none shadow-inner-soft transition-all min-h-[90px] resize-y"
                        maxLength={MAX_AD_TEXT_CHARS}
                        data-testid="ad-text-input"
                    />
                </div>

                {/* 4. Pricing Chips & Optional Expert Free-Text */}
                <div className="space-y-2">
                    <div className="flex items-center justify-between">
                        <label className="text-[11px] font-black text-theme-light uppercase tracking-wider block">
                            {t('marketplace.adPricingLabel', 'Preis / Richtwert (optional)')}
                        </label>
                        <Advanced>
                            <span className={`text-[10px] ${pricingCharCount > 40 ? 'text-rose-600 font-bold' : 'text-theme-light'}`}>
                                {pricingCharCount} / 40
                            </span>
                        </Advanced>
                    </div>

                    <div className="flex flex-wrap gap-1.5">
                        <button
                            type="button"
                            onClick={() => {
                                hasUserEditedPriceRef.current = true;
                                if (priceMode === 'free') {
                                    setPriceMode('none');
                                    setPricing('');
                                } else {
                                    setPriceMode('free');
                                    setPriceAmount('');
                                    setPricing(t('marketplace.priceChipFree', 'Kostenlos'));
                                }
                            }}
                            className={`px-3 py-1.5 rounded-xl text-xs font-bold border transition-all cursor-pointer ${
                                priceMode === 'free'
                                    ? 'bg-theme-primary text-white border-theme-primary'
                                    : 'bg-white text-theme-secondary border-theme-subtle hover:border-theme-primary/40'
                            }`}
                            data-testid="price-chip-free"
                        >
                            {t('marketplace.priceChipFree', 'Kostenlos')}
                        </button>
                        <button
                            type="button"
                            onClick={() => {
                                hasUserEditedPriceRef.current = true;
                                if (priceMode === 'negotiable') {
                                    setPriceMode('none');
                                    setPricing('');
                                } else {
                                    setPriceMode('negotiable');
                                    setPriceAmount('');
                                    setPricing(t('marketplace.priceChipNegotiable', 'VB'));
                                }
                            }}
                            className={`px-3 py-1.5 rounded-xl text-xs font-bold border transition-all cursor-pointer ${
                                priceMode === 'negotiable'
                                    ? 'bg-theme-primary text-white border-theme-primary'
                                    : 'bg-white text-theme-secondary border-theme-subtle hover:border-theme-primary/40'
                            }`}
                            data-testid="price-chip-negotiable"
                        >
                            {t('marketplace.priceChipNegotiable', 'VB')}
                        </button>
                        <button
                            type="button"
                            onClick={() => {
                                hasUserEditedPriceRef.current = true;
                                if (priceMode === 'standard') {
                                    setPriceMode('none');
                                    setPriceAmount('');
                                    setPricing('');
                                } else {
                                    const activeStd = priceStandardOptions.includes(priceStandardName)
                                        ? priceStandardName
                                        : priceStandardOptions[0];
                                    setPriceStandardName(activeStd);
                                    setPriceMode('standard');
                                    const amt = priceAmount.trim();
                                    setPricing(amt ? `${amt} ${activeStd}` : '');
                                }
                            }}
                            className={`px-3 py-1.5 rounded-xl text-xs font-bold border transition-all cursor-pointer ${
                                priceMode === 'standard'
                                    ? 'bg-theme-primary text-white border-theme-primary'
                                    : 'bg-white text-theme-secondary border-theme-subtle hover:border-theme-primary/40'
                            }`}
                            data-testid="price-chip-freetaler"
                        >
                            {priceStandardOptions.length > 1
                                ? t('marketplace.priceChipStandard', 'Gutschein-Standard')
                                : priceStandardOptions[0]}
                        </button>
                        <button
                            type="button"
                            onClick={() => {
                                hasUserEditedPriceRef.current = true;
                                if (priceMode === 'freetext') {
                                    setPriceMode('none');
                                    setPriceAmount('');
                                    setPricing('');
                                } else {
                                    setPriceMode('freetext');
                                }
                            }}
                            className={`px-3 py-1.5 rounded-xl text-xs font-bold border transition-all cursor-pointer ${
                                priceMode === 'freetext'
                                    ? 'bg-theme-primary text-white border-theme-primary'
                                    : 'bg-white text-theme-secondary border-theme-subtle hover:border-theme-primary/40'
                            }`}
                            data-testid="price-chip-freetext"
                        >
                            {t('marketplace.priceChipFreetext', 'Freitext')}
                        </button>
                    </div>

                    {priceMode === 'standard' && (
                        <div className="flex items-center gap-2 flex-wrap">
                            <Input
                                value={priceAmount}
                                onChange={(e) => {
                                    hasUserEditedPriceRef.current = true;
                                    const val = e.target.value;
                                    setPriceAmount(val);
                                    setPricing(val.trim() ? `${val.trim()} ${priceStandardName}` : '');
                                }}
                                placeholder={t('marketplace.adPriceAmountPlaceholder', 'z. B. 10')}
                                className="max-w-[160px]"
                                data-testid="ad-price-amount-input"
                            />
                            {priceStandardOptions.length > 1 ? (
                                <select
                                    value={priceStandardName}
                                    onChange={(e) => {
                                        hasUserEditedPriceRef.current = true;
                                        const nextStd = e.target.value;
                                        setPriceStandardName(nextStd);
                                        setPricing(priceAmount.trim() ? `${priceAmount.trim()} ${nextStd}` : '');
                                    }}
                                    className="px-3 py-2 rounded-xl border border-theme-subtle bg-white text-xs font-bold text-theme-secondary focus:outline-none focus:ring-2 focus:ring-theme-primary/20"
                                    data-testid="ad-price-standard-select"
                                >
                                    {priceStandardOptions.map((stdName) => (
                                        <option key={stdName} value={stdName}>
                                            {stdName}
                                        </option>
                                    ))}
                                </select>
                            ) : (
                                <span className="text-xs font-bold text-theme-secondary">
                                    {priceStandardName}
                                </span>
                            )}
                        </div>
                    )}

                    {priceMode === 'freetext' && pricing.trim() && (
                        <div className="flex items-center justify-between gap-2 px-3 py-1.5 rounded-xl bg-slate-50 border border-theme-subtle text-xs text-theme-secondary">
                            <span className="truncate font-medium">{pricing}</span>
                            <button
                                type="button"
                                onClick={() => {
                                    hasUserEditedPriceRef.current = true;
                                    setPriceMode('none');
                                    setPriceAmount('');
                                    setPricing('');
                                }}
                                className="text-theme-light hover:text-rose-600 font-bold px-1 cursor-pointer"
                                title={t('common.clear', 'Zurücksetzen')}
                                data-testid="price-chip-custom-clear"
                            >
                                ×
                            </button>
                        </div>
                    )}

                    {(() => {
                        const customPricingInput = (
                            <Input
                                value={pricing}
                                onChange={(e) => {
                                    hasUserEditedPriceRef.current = true;
                                    setPriceMode('freetext');
                                    setPricing(e.target.value);
                                }}
                                placeholder={t('marketplace.adPricingPlaceholder', 'z. B. 1 Std. Hilfe, Tausch gegen Honig')}
                                maxLength={40}
                                data-testid="ad-pricing-input"
                            />
                        );
                        return priceMode === 'freetext' ? (
                            customPricingInput
                        ) : (
                            <Advanced>{customPricingInput}</Advanced>
                        );
                    })()}
                </div>

                {/* 5. Duration: Expert mode only for Offer/Request (Events expire automatically after event date) */}
                {kind !== 'event' && (
                    <Advanced>
                    <div className="space-y-1.5">
                        <label className="text-[11px] font-black text-theme-light uppercase tracking-wider block">
                            {t('marketplace.adDurationLabel', 'Laufzeit')}
                        </label>
                        {!isEditMode ? (
                            <div className="space-y-2">
                                <SegmentedTabs<string>
                                    fullWidth
                                    activeTab={String(durationDays)}
                                    onChange={(tab) => setDurationDays(Number(tab))}
                                    tabs={[
                                        { id: '30', label: t('marketplace.duration30Days', '30 Tage') },
                                        { id: '90', label: t('marketplace.duration90Days', '90 Tage (Standard)') },
                                        { id: '180', label: t('marketplace.duration180Days', '180 Tage') },
                                    ]}
                                />
                                <p className="text-[11px] text-theme-light leading-snug">
                                    {t('marketplace.adDurationHint', 'Du kannst dein Inserat jederzeit vor oder nach Ablauf beliebig oft verlängern.')}
                                </p>
                            </div>
                        ) : (
                            <div className="p-3 rounded-xl bg-bg-app border border-theme-subtle flex items-center gap-2 text-xs text-theme-secondary">
                                <Calendar size={15} className="text-theme-primary shrink-0" />
                                <span>
                                    {t(
                                        'marketplace.adEditingDurationInfo',
                                        'Restlaufzeit: noch {{days}} Tage (bis {{date}}). Eine Verlängerung ist nach dem Speichern per Klick auf „Verlängern“ möglich.',
                                        {
                                            days: Math.max(
                                                0,
                                                Math.ceil(
                                                    ((targetAd?.expiresAt || 0) * 1000 - Date.now()) /
                                                        86_400_000,
                                                ),
                                            ),
                                            date: formatExpiryDate(targetAd?.expiresAt || 0),
                                        },
                                    )}
                                </span>
                            </div>
                        )}
                    </div>
                    </Advanced>
                )}

                {/* 6. More details (Image Upload + Is Remote) */}
                <AdvancedDisclosure
                    title={t('marketplace.adMoreDetailsTitle', 'Weitere Angaben (Bild & Online)')}
                    isCustom={Boolean(imageSlots.length > 0 || targetAd?.imageToken || isRemote)}
                    toggleTestId="ad-more-details-toggle"
                    contentTestId="ad-more-details-content"
                >
                    <div className="space-y-4">
                        {/* Image upload section (optional, up to 3 images per ad) */}
                        <div className="space-y-1.5">
                            <div className="flex items-center justify-between">
                                <label className="text-[11px] font-black text-theme-light uppercase tracking-wider block">
                                    {t('marketplace.adImagesLabel', 'Bilder (optional, max. {{max}})', { max: MAX_IMAGES_PER_AD })}
                                </label>
                                <span className="text-[10px] font-semibold text-theme-light" data-testid="media-quota-badge">
                                    {(() => {
                                        const savedCount =
                                            (targetAd?.imageToken ? 1 : 0) +
                                            (targetAd?.extraImageTokens?.length ?? 0);
                                        const effectiveUsed = Math.max(
                                            0,
                                            (mediaUsedCount ?? 0) + (imagesDirty ? imageSlots.length - savedCount : 0),
                                        );
                                        return t('marketplace.mediaQuotaStatus', '{{used}} von {{max}} Bildern belegt', {
                                            used: effectiveUsed,
                                            max: mediaMaxCount ?? MAX_ADS_PER_CARD,
                                        });
                                    })()}
                                </span>
                            </div>

                            <div className="p-3 rounded-2xl bg-bg-app/50 border border-theme-subtle space-y-3">
                                <input
                                    ref={fileInputRef}
                                    type="file"
                                    accept="image/*"
                                    multiple
                                    data-testid="ad-image-file-input"
                                    onChange={handleImageFileChange}
                                    className="hidden"
                                />

                                {imageSlots.length > 0 && (
                                    <div className="grid grid-cols-3 gap-2">
                                        {imageSlots.map((slot, idx) => (
                                            <div
                                                key={slot.id}
                                                className="relative rounded-xl overflow-hidden border border-theme-subtle bg-white aspect-square flex items-center justify-center"
                                            >
                                                {slot.previewUri ? (
                                                    <img
                                                        src={slot.previewUri}
                                                        alt={idx === 0 ? 'Ad preview' : `Ad preview ${idx + 1}`}
                                                        className="w-full h-full object-cover"
                                                    />
                                                ) : (
                                                    <div className="w-full h-full bg-bg-app animate-pulse" aria-hidden="true" />
                                                )}
                                                {idx === 0 && (
                                                    <span className="absolute bottom-1 left-1 px-1.5 py-0.5 rounded bg-black/60 text-white text-[9px] font-bold">
                                                        {t('marketplace.adCoverImageBadge', 'Titelbild')}
                                                    </span>
                                                )}
                                                <button
                                                    type="button"
                                                    data-testid={idx === 0 ? 'ad-image-remove-btn' : `ad-image-remove-btn-${idx}`}
                                                    onClick={() => handleRemoveImageAt(idx)}
                                                    aria-label={t('marketplace.adImageRemove', 'Bild entfernen')}
                                                    className="absolute top-1 right-1 p-1 rounded-full bg-black/65 text-white hover:bg-black/85 transition-colors"
                                                >
                                                    <Trash2 size={12} />
                                                </button>
                                            </div>
                                        ))}
                                    </div>
                                )}

                                {imageSlots.length < MAX_IMAGES_PER_AD && (
                                    <div className="flex items-center gap-3">
                                        <Button
                                            type="button"
                                            size="xs"
                                            variant="outline"
                                            onClick={() => fileInputRef.current?.click()}
                                            className="flex items-center gap-1.5"
                                        >
                                            <Upload size={13} />
                                            <span>
                                                {imageSlots.length === 0
                                                    ? t('marketplace.adImageUpload', 'Bild auswählen')
                                                    : t('marketplace.adImageAddMore', 'Weiteres Bild')}
                                            </span>
                                        </Button>
                                        <span className="text-[10px] text-theme-light leading-snug">
                                            {t('marketplace.adImageHint', 'Max. 800×800 Pixel, WebP komprimiert (max. 100 KB).')}
                                        </span>
                                    </div>
                                )}
                            </div>
                        </div>

                        {/* Is remote toggle */}
                        <div>
                            <label className="flex items-start gap-3 p-3 rounded-xl bg-bg-app/50 border border-theme-subtle cursor-pointer hover:bg-bg-app transition-colors">
                                <input
                                    type="checkbox"
                                    checked={isRemote}
                                    onChange={(e) => setIsRemote(e.target.checked)}
                                    className="mt-0.5 rounded text-theme-primary focus:ring-theme-primary"
                                    data-testid="ad-is-remote-checkbox"
                                />
                                <div className="min-w-0">
                                    <span className="text-xs font-bold text-theme-secondary block">
                                        {t('marketplace.adIsRemoteLabel', 'Ortsunabhängig / Online / Versand (überregional sichtbar)')}
                                    </span>
                                    <span className="text-[11px] text-theme-light block mt-0.5 leading-snug">
                                        {t('marketplace.adIsRemoteDesc', 'Dieses Inserat wird auch bei regionaler Filterung als ortsunabhängig angezeigt.')}
                                    </span>
                                </div>
                            </label>
                        </div>
                    </div>
                </AdvancedDisclosure>

                {/* 7. Publish immediately toggle (on create only; clear draft notice without dead checkbox when card is unpublished) */}
                {!isEditMode && !cardPublished && (
                    <div
                        data-testid="ad-card-unpublished-notice"
                        className="flex flex-col sm:flex-row sm:items-center justify-between gap-3 p-3.5 rounded-2xl border border-amber-200/80 bg-amber-50/70"
                    >
                        <div className="min-w-0">
                            <span className="text-xs font-bold text-amber-950 block">
                                {t('marketplace.adSavedAsDraftTitle', 'Wird zuerst als Entwurf gespeichert')}
                            </span>
                            <span className="text-[11px] text-amber-900/85 block mt-0.5 leading-snug">
                                {t(
                                    'marketplace.adPublishNowCardUnpublishedHint',
                                    'Wird zunächst lokal als Entwurf gespeichert. Anschließend kannst du es zusammen mit deiner Visitenkarte veröffentlichen.',
                                )}
                            </span>
                        </div>
                        <Button
                            type="button"
                            variant="outline"
                            size="xs"
                            data-testid="ad-open-profile-to-publish-btn"
                            className="shrink-0 self-start sm:self-center"
                            disabled={isSaving || isCompressingImage}
                            onClick={() => void handleOpenProfileToPublish()}
                        >
                            {title.trim().length > 0
                                ? t('marketplace.saveDraftAndOpenProfileBtn', 'Entwurf speichern & freigeben')
                                : t('marketplace.openProfileToPublishBtn', 'Visitenkarte freigeben')}
                        </Button>
                    </div>
                )}
                {!isEditMode && cardPublished && (
                    <label
                        className={`flex items-start gap-3 p-3.5 rounded-2xl border transition-colors ${
                            isLimitReached
                                ? 'bg-slate-50/80 border-slate-200 cursor-not-allowed opacity-80'
                                : publishNow
                                    ? 'bg-emerald-50/60 border-emerald-300 cursor-pointer'
                                    : 'bg-slate-50/80 border-theme-subtle cursor-pointer hover:bg-bg-app'
                        }`}
                    >
                        <input
                            type="checkbox"
                            checked={publishNow && !isLimitReached}
                            disabled={isLimitReached}
                            onChange={(e) => setPublishNow(e.target.checked)}
                            className="mt-0.5 rounded accent-theme-primary"
                            data-testid="ad-publish-now-checkbox"
                        />
                        <div className="min-w-0">
                            <span className="text-xs font-bold text-theme-secondary block">
                                {t('marketplace.adPublishNowLabel', 'Direkt veröffentlichen')}
                            </span>
                            <span className="text-[11px] text-theme-light block mt-0.5 leading-snug">
                                {isLimitReached
                                    ? t(
                                          'marketplace.adPublishNowLimitHint',
                                          'Das Limit von {{limit}} veröffentlichten Inseraten ist erreicht. Du kannst dieses Inserat aber als Entwurf speichern.',
                                          { limit: maxAds },
                                      )
                                    : publishNow
                                        ? t(
                                              'marketplace.adPublishNowActiveHint',
                                              'Das Inserat wird direkt auf der Pinnwand veröffentlicht.',
                                          )
                                        : t(
                                              'marketplace.adPublishNowHint',
                                              'Standardmäßig wird das Inserat erst einmal lokal als Entwurf gespeichert.',
                                          )}
                            </span>
                        </div>
                    </label>
                )}

                {/* Footer buttons */}
                <div className="flex flex-wrap items-center justify-end gap-2 pt-3 border-t border-theme-subtle/50">
                    <Button variant="secondary" size="sm" type="button" onClick={onClose} disabled={isSaving}>
                        {t('common.cancel', 'Abbrechen')}
                    </Button>
                    <Button
                        variant="primary"
                        size="sm"
                        type="submit"
                        data-testid="ad-submit-button"
                        disabled={isSaving || isCompressingImage || !title.trim() || (publishNow && isLimitReached)}
                    >
                        {isSaving
                            ? t('common.saving', 'Speichern...')
                            : isEditMode
                                ? t('common.save', 'Speichern')
                                : publishNow && cardPublished && !isLimitReached
                                    ? t('marketplace.saveAndPublishBtn', 'Speichern & Veröffentlichen')
                                    : t('marketplace.saveAsDraftBtn', 'Als Entwurf speichern')}
                    </Button>
                </div>
            </form>
        </ModalShell>
    );
};
