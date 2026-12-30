// src/components/geo/GeoRegionEditor.tsx
import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
    ChevronDown,
    ExternalLink,
    Globe,
    MapPin,
    Plus,
    RefreshCw,
    ShieldCheck,
    X,
} from 'lucide-react';
import { Address } from '../../types';
import { Advanced } from '../ui/Advanced';
import { Button } from '../ui/Button';
import { Disclosure } from '../ui/Disclosure';
import { HelpIcon } from '../ui/HelpIcon';
import { Input } from '../ui/Input';
import {
    applyPrivacyJitter,
    buildOsmCheckUrl,
    DEFAULT_GEO_RADIUS_KM,
    formatGeoCircle,
    GEO_RADIUS_PRESETS,
    GeoCircle,
    isValidGeoEntry,
    MAX_GEO_ENTRIES,
    MAX_GEO_RADIUS_KM,
    MIN_GEO_RADIUS_KM,
    normalizeGeoList,
    parseGeoCircle,
} from '../../utils/geoUtils';
import { openStrictHttpsUrl } from '../../utils/externalLinks';
import { formatGeoChipLabel } from '../../utils/offlineGeoMap';
import {
    GeoPlaceAnchor,
    GeoPlaceAnchorSource,
    GeoPlacePendingState,
    GeoPlacePicker,
} from './GeoPlacePicker';
import { GEO_CIRCLE_PALETTE, OfflineGeoMapPreview } from './OfflineGeoMapPreview';

export interface PrimaryOriginAnchor {
    lat: number;
    lon: number;
    label?: string;
    source: GeoPlaceAnchorSource;
}

export interface GeoRegionEditorProps {
    geo: string[];
    onChange: (nextGeo: string[]) => void;
    addressForShortcut?: Address;
    compact?: boolean;
    onPendingSearchChange?: (pending: GeoPlacePendingState) => void;
    onPrimaryOriginAnchorChange?: (anchor: PrimaryOriginAnchor | null) => void;
    expandSignal?: number;
    focusSignal?: number;
    pendingError?: string | null;
}

const PRESET_LABEL_KEYS: Record<(typeof GEO_RADIUS_PRESETS)[number], { key: string; fallback: string }> = {
    5: { key: 'profile.geo.tierHome', fallback: 'Wohnort (5 km)' },
    20: { key: 'profile.geo.tierRegion', fallback: 'Region (20 km)' },
    80: { key: 'profile.geo.tierSupraregional', fallback: 'Überregional (80 km)' },
    300: { key: 'profile.geo.tierMacro', fallback: 'Großraum (300 km)' },
};

interface EphemeralAnchor {
    lat: number;
    lon: number;
    exact: boolean;
    label?: string;
    source: GeoPlaceAnchorSource;
}

/**
 * Address-independent, offline-first collapsible editor for 0..3 privacy-jittered circular
 * geo regions (`lat:lon:radius_km`) using the shared `GeoPlacePicker` and offline SVG preview.
 * First choose the place (starts at 5 km), then adjust its radius on the region card.
 */
export const GeoRegionEditor: React.FC<GeoRegionEditorProps> = ({
    geo,
    onChange,
    addressForShortcut,
    compact = false,
    onPendingSearchChange,
    onPrimaryOriginAnchorChange,
    expandSignal = 0,
    focusSignal = 0,
    pendingError = null,
}) => {
    const { t } = useTranslation();

    const normalizedEntries = useMemo(() => normalizeGeoList(geo), [geo]);
    const parsedCircles = useMemo(
        () => normalizedEntries.map((entry) => parseGeoCircle(entry)).filter((c): c is GeoCircle => Boolean(c)),
        [normalizedEntries],
    );

    // Ephemeral in-RAM anchors keyed by canonical string so we never persist raw locations
    // and never random-walk when reopening a saved profile.
    const [anchorByEntry, setAnchorByEntry] = useState<Record<string, EphemeralAnchor>>({});
    const [isExpanded, setIsExpanded] = useState<boolean>(() => normalizedEntries.length === 0);
    const userInteractedRef = useRef(false);
    const [showPrivacyInfo, setShowPrivacyInfo] = useState<boolean>(false);
    const [isPickerOpen, setIsPickerOpen] = useState<boolean>(false);
    const [searchQuery, setSearchQuery] = useState('');
    const [pickerIsSearching, setPickerIsSearching] = useState(false);
    const [focusPending, setFocusPending] = useState(false);
    const [exactCenter, setExactCenter] = useState<boolean>(false);
    const [strongProtection, setStrongProtection] = useState<boolean>(false);
    const [recognizedNotice, setRecognizedNotice] = useState<{
        label: string;
        exact: boolean;
        publicLabel?: string;
    } | null>(null);
    const [manualEntryInput, setManualEntryInput] = useState('');
    const [customRadiusDrafts, setCustomRadiusDrafts] = useState<Record<string, string>>({});

    const entriesRef = useRef(normalizedEntries);
    const exactCenterRef = useRef(exactCenter);
    const strongProtectionRef = useRef(strongProtection);
    const lastExpandSignalRef = useRef(expandSignal);
    const lastFocusSignalRef = useRef(focusSignal);
    entriesRef.current = normalizedEntries;
    exactCenterRef.current = exactCenter;
    strongProtectionRef.current = strongProtection;

    useEffect(() => {
        if (!userInteractedRef.current) {
            setIsExpanded(normalizedEntries.length === 0);
        }
    }, [normalizedEntries.length]);

    useEffect(() => {
        if (expandSignal > 0 && expandSignal !== lastExpandSignalRef.current) {
            lastExpandSignalRef.current = expandSignal;
            userInteractedRef.current = true;
            setIsExpanded(true);
            if (entriesRef.current.length > 0 && searchQuery.trim().length > 0) {
                setIsPickerOpen(true);
            }
        }
    }, [expandSignal, searchQuery]);

    useEffect(() => {
        if (focusSignal > 0 && focusSignal !== lastFocusSignalRef.current) {
            lastFocusSignalRef.current = focusSignal;
            setFocusPending(true);
        }
    }, [focusSignal]);

    const handleFocusConsumed = useCallback(() => {
        setFocusPending(false);
    }, []);

    const showPicker = normalizedEntries.length === 0 || isPickerOpen;
    const effectiveHasText = showPicker && searchQuery.trim().length > 0;
    const effectiveIsSearching = isExpanded && showPicker && pickerIsSearching;

    useEffect(() => {
        onPendingSearchChange?.({
            hasText: effectiveHasText,
            isSearching: effectiveIsSearching,
            query: effectiveHasText ? searchQuery : '',
        });
    }, [effectiveHasText, effectiveIsSearching, searchQuery, onPendingSearchChange]);

    // Notify parent of the ephemeral raw anchor for geo[0] (never persisted in profile.geo).
    useEffect(() => {
        if (!onPrimaryOriginAnchorChange) return;
        const primaryRaw = normalizedEntries[0];
        const primaryAnchor = primaryRaw ? anchorByEntry[primaryRaw] : undefined;
        if (primaryAnchor) {
            onPrimaryOriginAnchorChange({
                lat: primaryAnchor.lat,
                lon: primaryAnchor.lon,
                ...(primaryAnchor.label ? { label: primaryAnchor.label } : {}),
                source: primaryAnchor.source,
            });
        } else {
            onPrimaryOriginAnchorChange(null);
        }
    }, [normalizedEntries, anchorByEntry, onPrimaryOriginAnchorChange]);

    const handleToggleOpen = (next: boolean) => {
        userInteractedRef.current = true;
        if (!next) {
            // Closing unmounts GeoPlacePicker which aborts any in-flight search; keep searchQuery intact.
            setPickerIsSearching(false);
        }
        setIsExpanded(next);
    };

    const handlePickerPendingChange = useCallback((pending: GeoPlacePendingState) => {
        setPickerIsSearching(pending.isSearching);
    }, []);

    const originAnchors = useMemo(
        () => normalizedEntries.map((entry) => anchorByEntry[entry] ?? null),
        [normalizedEntries, anchorByEntry],
    );

    const buildCircleFromAnchor = (
        anchorLat: number,
        anchorLon: number,
        radiusKm: number,
        useExactCenter: boolean = exactCenterRef.current,
        useStrongProtection: boolean = strongProtectionRef.current,
    ): string | null => {
        const coords = useExactCenter
            ? { lat: anchorLat, lon: anchorLon }
            : applyPrivacyJitter(anchorLat, anchorLon, radiusKm, {
                  strongProtection: useStrongProtection,
              });
        return formatGeoCircle(coords.lat, coords.lon, radiusKm);
    };

    const handlePlaceSelected = (anchor: GeoPlaceAnchor) => {
        userInteractedRef.current = true;
        const currentEntries = entriesRef.current;
        if (currentEntries.length >= MAX_GEO_ENTRIES) return;
        const resolvedExact = exactCenterRef.current;
        const formatted = buildCircleFromAnchor(
            anchor.lat,
            anchor.lon,
            DEFAULT_GEO_RADIUS_KM,
            resolvedExact,
            strongProtectionRef.current,
        );
        if (!formatted) return;

        const next = normalizeGeoList([...currentEntries, formatted]);
        setAnchorByEntry((prev) => ({
            ...prev,
            [formatted]: {
                lat: anchor.lat,
                lon: anchor.lon,
                exact: resolvedExact,
                label: anchor.label,
                source: anchor.source,
            },
        }));
        const publicLabel = !resolvedExact ? formatGeoChipLabel(formatted, t) : undefined;
        onChange(next);
        setSearchQuery('');
        setPickerIsSearching(false);
        setRecognizedNotice(
            anchor.label ? { label: anchor.label, exact: resolvedExact, publicLabel } : null,
        );
        setExactCenter(false);
        setIsPickerOpen(false);
        setIsExpanded(true);
    };

    const clearDraftForEntry = (rawEntry: string) => {
        setCustomRadiusDrafts((prev) => {
            if (!(rawEntry in prev)) return prev;
            const copy = { ...prev };
            delete copy[rawEntry];
            return copy;
        });
    };

    const handleChangeRadius = (idx: number, nextRadiusKm: number) => {
        if (!Number.isInteger(nextRadiusKm) || nextRadiusKm < MIN_GEO_RADIUS_KM || nextRadiusKm > MAX_GEO_RADIUS_KM) {
            return;
        }
        userInteractedRef.current = true;
        const currentRaw = normalizedEntries[idx];
        const currentCircle = parsedCircles[idx];
        if (!currentRaw || !currentCircle) return;

        const anchor = anchorByEntry[currentRaw];
        const updatedRaw = anchor
            ? buildCircleFromAnchor(
                  anchor.lat,
                  anchor.lon,
                  nextRadiusKm,
                  anchor.exact,
                  strongProtectionRef.current,
              )
            : formatGeoCircle(currentCircle.lat, currentCircle.lon, nextRadiusKm);
        if (!updatedRaw) return;

        const copy = [...normalizedEntries];
        copy[idx] = updatedRaw;
        const next = normalizeGeoList(copy);
        if (anchor) {
            setAnchorByEntry((prev) => ({ ...prev, [updatedRaw]: anchor }));
        }
        clearDraftForEntry(currentRaw);
        setRecognizedNotice(null);
        onChange(next);
    };

    const handleReroll = (idx: number) => {
        userInteractedRef.current = true;
        const currentRaw = normalizedEntries[idx];
        const currentCircle = parsedCircles[idx];
        if (!currentRaw || !currentCircle) return;
        const anchor = anchorByEntry[currentRaw];
        if (!anchor) return;

        const updatedRaw = buildCircleFromAnchor(
            anchor.lat,
            anchor.lon,
            currentCircle.radiusKm,
            false,
            strongProtectionRef.current,
        );
        if (!updatedRaw) return;

        const copy = [...normalizedEntries];
        copy[idx] = updatedRaw;
        const next = normalizeGeoList(copy);
        setAnchorByEntry((prev) => ({
            ...prev,
            [updatedRaw]: { ...anchor, exact: false },
        }));
        clearDraftForEntry(currentRaw);
        setRecognizedNotice(null);
        onChange(next);
    };

    const handleRemove = (idx: number) => {
        userInteractedRef.current = true;
        const removedRaw = normalizedEntries[idx];
        const next = normalizedEntries.filter((_, i) => i !== idx);
        if (removedRaw) {
            clearDraftForEntry(removedRaw);
        }
        onChange(next);
        setRecognizedNotice(null);
        if (next.length === 0) {
            setIsExpanded(true);
        }
    };

    const handleAddManualEntry = () => {
        const trimmed = manualEntryInput.trim();
        if (!isValidGeoEntry(trimmed) || entriesRef.current.length >= MAX_GEO_ENTRIES) return;
        userInteractedRef.current = true;
        setSearchQuery('');
        setPickerIsSearching(false);
        onChange(normalizeGeoList([...entriesRef.current, trimmed]));
        setManualEntryInput('');
        setRecognizedNotice(null);
        setIsPickerOpen(false);
        setIsExpanded(true);
    };

    const collapsedSubtitle =
        !isExpanded && parsedCircles.length > 0 ? (
            <div className="flex flex-wrap items-center gap-1.5 mt-1" data-testid="profile-geo-summary">
                {parsedCircles.map((circle, idx) => {
                    const raw = normalizedEntries[idx];
                    return (
                        <span
                            key={raw || idx}
                            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full bg-white border border-theme-subtle text-[11px] font-semibold text-theme-secondary"
                        >
                            <MapPin size={11} className="text-theme-primary shrink-0" />
                            <span>{formatGeoChipLabel(circle, t)}</span>
                            <Advanced>
                                <span className="text-[10px] font-mono text-theme-light">({raw})</span>
                            </Advanced>
                        </span>
                    );
                })}
            </div>
        ) : undefined;

    return (
        <div
            className="rounded-2xl bg-theme-primary/[0.04] border border-theme-primary/25 overflow-hidden"
            data-testid="profile-geo-section"
        >
            <Disclosure
                open={isExpanded}
                onOpenChange={handleToggleOpen}
                toggleTestId="geo-region-disclosure-toggle"
                contentTestId="geo-region-disclosure-content"
                icon={<Globe size={15} className="text-theme-primary" />}
                title={
                    <span className="text-xs font-black uppercase tracking-wider text-theme-secondary">
                        {t('profile.geo.titleShort', 'Standort / Heimatregion')}
                    </span>
                }
                badge={
                    <span className="text-[11px] font-semibold text-theme-primary">
                        {normalizedEntries.length > 0
                            ? t('profile.geo.selectedCount', '{{count}} / {{max}} aktiv', {
                                  count: normalizedEntries.length,
                                  max: MAX_GEO_ENTRIES,
                              })
                            : t('profile.geo.recommendedBadge', 'Stark empfohlen')}
                    </span>
                }
                subtitle={collapsedSubtitle}
                headerAccessory={<HelpIcon topic="geoRegion" size={15} />}
                buttonClassName="w-full flex items-center justify-between gap-2 px-3 py-2.5 text-left hover:bg-theme-primary/[0.03] transition-colors cursor-pointer"
                contentClassName="px-1.5 sm:px-2.5 pb-2.5 sm:pb-3 pt-1 space-y-2.5 border-t border-theme-primary/15"
            >
                <p className="text-[11px] text-theme-light leading-snug px-1" data-testid="geo-primary-hint">
                    {t(
                        'profile.geo.primaryLocationNote',
                        '1. Eintrag = Hauptstandort (auch Standard für deine Marktplatz-Suche).',
                    )}
                </p>

                {pendingError && (
                    <p
                        className="text-[11px] font-medium text-rose-800 bg-rose-50 border border-rose-200 rounded-lg px-2.5 py-1.5 leading-snug"
                        data-testid="geo-pending-save-error"
                    >
                        {pendingError}
                    </p>
                )}

                {normalizedEntries.length === 0 && !pendingError && (
                    <p
                        className="p-2 rounded-xl bg-amber-500/10 border border-amber-500/25 text-amber-950 text-[11px] leading-snug"
                        data-testid="geo-empty-recommendation"
                    >
                        {t(
                            'profile.geo.emptyShortNotice',
                            'Empfohlen für lokale Angebote & Gutscheine — schützt Straße/Hausnummer (ca. 2–5 km Versatz).',
                        )}
                    </p>
                )}

                {recognizedNotice && (
                    <p
                        className="text-[11px] text-emerald-700 bg-emerald-50 border border-emerald-200 rounded-lg px-2.5 py-1.5 font-medium"
                        data-testid="geo-recognized-banner"
                    >
                        {recognizedNotice.exact
                            ? t('profile.geo.recognizedPlaceExact', 'Übernommen: {{label}} (exakter Mittelpunkt)', {
                                  label: recognizedNotice.label,
                              })
                            : recognizedNotice.publicLabel
                              ? t(
                                    'profile.geo.recognizedPlaceWithPublic',
                                    'Übernommen: {{label}} — im Inserat/Gutschein sichtbar: {{publicLabel}} (leicht zufällig versetzt).',
                                    {
                                        label: recognizedNotice.label,
                                        publicLabel: recognizedNotice.publicLabel,
                                    },
                                )
                              : t('profile.geo.recognizedPlace', 'Übernommen: {{label}} (leicht versetzt)', {
                                    label: recognizedNotice.label,
                                })}
                    </p>
                )}

                {/* Active region cards */}
                {parsedCircles.length > 0 && (
                    <div className="space-y-2" data-testid="profile-geo-chips">
                        {parsedCircles.map((circle, idx) => {
                            const raw = normalizedEntries[idx];
                            const hasAnchor = Boolean(anchorByEntry[raw]);
                            const palette = GEO_CIRCLE_PALETTE[idx % GEO_CIRCLE_PALETTE.length];
                            const customDraft = customRadiusDrafts[raw] ?? String(circle.radiusKm);
                            const parsedCustomRadius = Number(customDraft);
                            const isValidCustomRadius =
                                Number.isInteger(parsedCustomRadius) &&
                                parsedCustomRadius >= MIN_GEO_RADIUS_KM &&
                                parsedCustomRadius <= MAX_GEO_RADIUS_KM;
                            return (
                                <div
                                    key={raw}
                                    className="rounded-xl bg-white border border-theme-subtle shadow-2xs overflow-hidden"
                                    data-testid={`geo-region-card-${idx}`}
                                >
                                    <div className="p-2 sm:p-2.5 space-y-2">
                                        <div className="flex items-center justify-between gap-2">
                                            <div className="flex items-center gap-1.5 min-w-0">
                                                <MapPin size={13} className="shrink-0" style={{ color: palette.stroke }} />
                                                <span className="text-xs font-bold text-theme-secondary truncate">
                                                    {formatGeoChipLabel(circle, t)}
                                                </span>
                                                <Advanced>
                                                    <span className="text-[11px] font-mono text-theme-light shrink-0">
                                                        ({raw})
                                                    </span>
                                                </Advanced>
                                            </div>
                                            <button
                                                type="button"
                                                onClick={() => handleRemove(idx)}
                                                aria-label={t('profile.geo.removeRegion', 'Region entfernen')}
                                                data-testid={`geo-remove-${idx}`}
                                                className="p-1 rounded-lg text-theme-light hover:text-rose-600 hover:bg-rose-50 cursor-pointer shrink-0"
                                            >
                                                <X size={13} />
                                            </button>
                                        </div>

                                        {/* 4 clear radius tiers (shown only after a place is chosen) */}
                                        <div className="grid grid-cols-2 sm:grid-cols-4 gap-1.5">
                                            {GEO_RADIUS_PRESETS.map((presetKm) => {
                                                const active = circle.radiusKm === presetKm;
                                                const meta = PRESET_LABEL_KEYS[presetKm];
                                                return (
                                                    <button
                                                        key={presetKm}
                                                        type="button"
                                                        data-testid={`geo-tier-${idx}-${presetKm}`}
                                                        onClick={() => handleChangeRadius(idx, presetKm)}
                                                        className={`px-1.5 py-1.5 rounded-lg text-[10.5px] sm:text-[11px] font-semibold border transition-colors cursor-pointer text-center leading-tight whitespace-normal break-words ${
                                                            active
                                                                ? 'bg-theme-primary text-white border-theme-primary'
                                                                : 'bg-bg-app/60 text-theme-secondary border-theme-subtle hover:border-theme-primary/50'
                                                        }`}
                                                    >
                                                        <span>{t(meta.key, meta.fallback)}</span>
                                                    </button>
                                                );
                                            })}
                                        </div>

                                        <p
                                            className="text-[11px] text-theme-light leading-snug"
                                            data-testid={`geo-radius-explanation-${idx}`}
                                        >
                                            {t(
                                                'profile.geo.radiusExplanation',
                                                'Ein kleinerer Kreis hält deine Gutscheine eher in deiner Nähe — und du bekommst eher Gutscheine aus deiner Region.',
                                            )}
                                        </p>

                                        <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
                                            <div className="flex flex-wrap items-center gap-1.5">
                                                {hasAnchor && (
                                                    <Button
                                                        type="button"
                                                        size="xs"
                                                        variant="outline"
                                                        data-testid={`geo-reroll-${idx}`}
                                                        onClick={() => handleReroll(idx)}
                                                    >
                                                        <RefreshCw size={11} className="mr-1 text-theme-primary" />
                                                        {t('profile.geo.rerollBtn', 'Neu platzieren')}
                                                    </Button>
                                                )}
                                                <Button
                                                    type="button"
                                                    size="xs"
                                                    variant="outline"
                                                    data-testid={`geo-osm-check-${idx}`}
                                                    onClick={() => void openStrictHttpsUrl(buildOsmCheckUrl(circle))}
                                                >
                                                    <ExternalLink size={11} className="mr-1 text-theme-primary" />
                                                    {t('profile.geo.checkOnOsm', 'Auf OpenStreetMap prüfen')}
                                                </Button>
                                            </div>

                                            <Advanced>
                                                <div className="flex items-center gap-1">
                                                    <Input
                                                        type="number"
                                                        min={MIN_GEO_RADIUS_KM}
                                                        max={MAX_GEO_RADIUS_KM}
                                                        value={customDraft}
                                                        onChange={(e) =>
                                                            setCustomRadiusDrafts((prev) => ({
                                                                ...prev,
                                                                [raw]: e.target.value,
                                                            }))
                                                        }
                                                        className="w-20 px-2.5 text-xs font-mono"
                                                        data-testid={`geo-custom-radius-input-${idx}`}
                                                    />
                                                    <span className="text-[11px] text-theme-light">km</span>
                                                    <Button
                                                        type="button"
                                                        size="xs"
                                                        variant="outline"
                                                        disabled={!isValidCustomRadius}
                                                        data-testid={`geo-custom-radius-apply-${idx}`}
                                                        onClick={() => {
                                                            if (isValidCustomRadius) {
                                                                handleChangeRadius(idx, parsedCustomRadius);
                                                            }
                                                        }}
                                                    >
                                                        {t('common.apply', 'Übernehmen')}
                                                    </Button>
                                                </div>
                                            </Advanced>
                                        </div>
                                    </div>

                                    {compact ? (
                                        <div className="px-2 pb-2 sm:px-2.5 sm:pb-2.5">
                                            <OfflineGeoMapPreview
                                                circles={[circle]}
                                                originAnchors={[originAnchors[idx] ?? null]}
                                                colorIndex={idx}
                                                compact
                                                height={parsedCircles.length > 1 ? 260 : 280}
                                                showAnchorLegend={false}
                                            />
                                        </div>
                                    ) : (
                                        <OfflineGeoMapPreview
                                            circles={[circle]}
                                            originAnchors={[originAnchors[idx] ?? null]}
                                            colorIndex={idx}
                                            flush
                                            height={parsedCircles.length > 1 ? 260 : 360}
                                            showAnchorLegend={false}
                                        />
                                    )}
                                </div>
                            );
                        })}
                        {originAnchors.some((a) => a !== null) && (
                            <p
                                data-testid="geo-anchor-legend"
                                className="text-[11px] text-theme-light flex items-center gap-1.5"
                            >
                                <span className="inline-block w-2.5 h-2.5 rounded-full border border-dashed border-amber-600 shrink-0" />
                                <span>
                                    {t(
                                        'profile.geo.anchorLegend',
                                        'Gestrichelter Punkt = dein lokaler Bezugsort (wird nie gespeichert). Geteilt wird nur der markierte Kreis.',
                                    )}
                                </span>
                            </p>
                        )}
                    </div>
                )}

                {/* Add another region button for commuters */}
                {normalizedEntries.length > 0 && normalizedEntries.length < MAX_GEO_ENTRIES && !isPickerOpen && (
                    <div>
                        <Button
                            type="button"
                            size="xs"
                            variant="outline"
                            data-testid="geo-add-another-btn"
                            onClick={() => setIsPickerOpen(true)}
                        >
                            <Plus size={12} className="mr-1 text-theme-primary" />
                            {t('profile.geo.addAnotherBtn', 'Weiteren Bereich hinzufügen (max. 3)')}
                        </Button>
                    </div>
                )}

                {/* Region picker (shared GeoPlacePicker; starts at 5 km, size is adjusted after selection) */}
                {showPicker && normalizedEntries.length < MAX_GEO_ENTRIES && (
                    <div
                        className="p-2.5 rounded-xl bg-white border border-theme-subtle space-y-2.5"
                        data-testid="geo-picker-panel"
                    >
                        <div className="flex items-center justify-between gap-2">
                            <span className="text-[11px] font-bold text-theme-secondary">
                                {normalizedEntries.length === 0
                                    ? t('profile.geo.pickFirstTitle', 'Standort / Heimatregion festlegen (empfohlen)')
                                    : t('profile.geo.pickAnotherTitle', 'Weiteren Bereich hinzufügen')}
                            </span>
                            {normalizedEntries.length > 0 && (
                                <button
                                    type="button"
                                    onClick={() => {
                                        setSearchQuery('');
                                        setPickerIsSearching(false);
                                        setIsPickerOpen(false);
                                    }}
                                    className="text-[11px] text-theme-light hover:text-theme-secondary cursor-pointer"
                                >
                                    {t('common.cancel', 'Abbrechen')}
                                </button>
                            )}
                        </div>

                        <GeoPlacePicker
                            query={searchQuery}
                            onQueryChange={setSearchQuery}
                            addressForShortcut={addressForShortcut}
                            onSelectAnchor={handlePlaceSelected}
                            onPendingStateChange={handlePickerPendingChange}
                            focusOnRequest={focusPending}
                            onFocusConsumed={handleFocusConsumed}
                        >
                            <Advanced>
                                <div className="pt-2 border-t border-theme-subtle/60 space-y-2">
                                    <label className="flex items-center gap-2 cursor-pointer text-[11px] text-theme-secondary">
                                        <input
                                            type="checkbox"
                                            checked={strongProtection}
                                            onChange={(e) => setStrongProtection(e.target.checked)}
                                            className="rounded text-theme-primary focus:ring-theme-primary cursor-pointer"
                                            data-testid="geo-strong-protection-checkbox"
                                        />
                                        <span>
                                            {t(
                                                'profile.geo.strongProtectionLabel',
                                                'Stärkerer Schutz (größerer Versatz bis halber Radius, z. B. dünn besiedelt)',
                                            )}
                                        </span>
                                    </label>

                                    <label className="flex items-center gap-2 cursor-pointer text-[11px] text-theme-secondary">
                                        <input
                                            type="checkbox"
                                            checked={exactCenter}
                                            onChange={(e) => setExactCenter(e.target.checked)}
                                            className="rounded text-theme-primary focus:ring-theme-primary cursor-pointer"
                                            data-testid="geo-exact-center-checkbox"
                                        />
                                        <span>
                                            {t(
                                                'profile.geo.exactCenterLabel',
                                                'Ohne Zufalls-Versatz (exakt auf Bezugsort zentrieren, z. B. für öffentliche Geschäfte)',
                                            )}
                                        </span>
                                    </label>

                                    <div className="flex flex-col sm:flex-row sm:items-center gap-2">
                                        <Input
                                            value={manualEntryInput}
                                            onChange={(e) => setManualEntryInput(e.target.value)}
                                            placeholder="51.11:10.93:5"
                                            maxLength={24}
                                            className="w-full sm:w-44 text-xs font-mono"
                                            data-testid="geo-manual-input"
                                        />
                                        <Button
                                            type="button"
                                            size="xs"
                                            variant="outline"
                                            data-testid="geo-manual-add-btn"
                                            disabled={!isValidGeoEntry(manualEntryInput.trim())}
                                            onClick={handleAddManualEntry}
                                            className="w-full sm:w-auto justify-center"
                                        >
                                            <Plus size={12} className="mr-1 shrink-0" />
                                            {t('profile.geo.addManualBtn', 'Direkt hinzufügen')}
                                        </Button>
                                    </div>
                                </div>
                            </Advanced>
                        </GeoPlacePicker>
                    </div>
                )}

                {/* Collapsible privacy & strong-protection explanation */}
                <div className="pt-0.5 space-y-1.5">
                    <button
                        type="button"
                        data-testid="geo-privacy-info-toggle"
                        aria-expanded={showPrivacyInfo}
                        onClick={() => setShowPrivacyInfo((v) => !v)}
                        className="w-full flex items-center justify-between sm:justify-start gap-1.5 text-left text-[11px] font-medium text-theme-light hover:text-theme-secondary transition-colors cursor-pointer"
                    >
                        <span className="flex items-center gap-1.5 min-w-0">
                            <ShieldCheck size={13} className="text-emerald-600 shrink-0" />
                            <span>
                                {t('profile.geo.privacyInfoToggle', 'Wie schützt der Zufalls-Versatz meinen Wohnort?')}
                            </span>
                        </span>
                        <ChevronDown
                            size={12}
                            className={`shrink-0 transition-transform duration-150 ${showPrivacyInfo ? 'rotate-180' : ''}`}
                        />
                    </button>
                    {showPrivacyInfo && (
                        <div
                            data-testid="geo-privacy-info-body"
                            className="p-2 rounded-xl bg-white/80 border border-theme-subtle text-[11px] text-theme-secondary leading-snug space-y-2"
                        >
                            <p>
                                {t(
                                    'profile.geo.privacyInfoBody',
                                    'Schützt Straße/Hausnummer (ca. 2–5 km Versatz). Dein Kreis wird einmalig leicht zufällig versetzt; GPS arbeitet 100 % offline.',
                                )}
                            </p>
                            {!showPicker && (
                                <Advanced>
                                    <label className="flex items-center gap-2 cursor-pointer text-[11px] text-theme-secondary">
                                        <input
                                            type="checkbox"
                                            checked={strongProtection}
                                            onChange={(e) => setStrongProtection(e.target.checked)}
                                            className="rounded text-theme-primary focus:ring-theme-primary cursor-pointer"
                                            data-testid="geo-strong-protection-checkbox"
                                        />
                                        <span>
                                            {t(
                                                'profile.geo.strongProtectionLabel',
                                                'Stärkerer Schutz (größerer Versatz bis halber Radius, z. B. dünn besiedelt)',
                                            )}
                                        </span>
                                    </label>
                                </Advanced>
                            )}
                        </div>
                    )}
                </div>
            </Disclosure>
        </div>
    );
};
