// src/components/geo/OfflineGeoMapPreview.tsx
import React, { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { LocateFixed, Minus, Plus } from 'lucide-react';
import { GeoCircle } from '../../utils/geoUtils';
import {
    computeViewportForCircles,
    getOfflineCityFontSize,
    getVisibleOfflineCities,
    getVisibleWorldBorderPaths,
    MAX_ZOOM_LAT_SPAN,
    MIN_ZOOM_LAT_SPAN,
    projectGeoViewport,
    unwrapLonForViewport,
    zoomGeoViewport,
} from '../../utils/offlineGeoMap';

export interface OfflineGeoMapPreviewProps {
    circles: readonly GeoCircle[];
    originAnchors?: ReadonlyArray<{ lat: number; lon: number } | null>;
    compact?: boolean;
    flush?: boolean;
    height?: number;
    colorIndex?: number;
    showAnchorLegend?: boolean;
    /** Renders only a clean location dot + halo without dashed radius line or km label (for SearchOrigin preview). */
    markerOnly?: boolean;
    className?: string;
}

export const GEO_CIRCLE_PALETTE = [
    { stroke: '#0284c7', fill: 'rgba(2, 132, 199, 0.16)' },
    { stroke: '#0d9488', fill: 'rgba(13, 148, 136, 0.16)' },
    { stroke: '#6366f1', fill: 'rgba(99, 102, 241, 0.16)' },
] as const;

const SVG_W = 640;
const ZOOM_STEPS = [0.25, 0.5, 1, 2, 4, 8] as const;
const DEFAULT_ZOOM_INDEX = 2;

function serializeCirclesKey(circles: readonly GeoCircle[]): string {
    return circles.map((c) => `${c.lat}:${c.lon}:${c.radiusKm}`).join('|');
}

function serializeAnchorsKey(anchors?: ReadonlyArray<{ lat: number; lon: number } | null>): string {
    if (!anchors || anchors.length === 0) return '';
    return anchors.map((a) => (a ? `${a.lat}:${a.lon}` : '')).join('|');
}

/**
 * Pure 100% offline SVG overview map rendering 1..3 canonical geo circles over
 * bundled Natural Earth borders and GeoNames reference cities with interactive
 * button zoom and zero network requests.
 */
const OfflineGeoMapPreviewImpl: React.FC<OfflineGeoMapPreviewProps> = ({
    circles,
    originAnchors = [],
    compact = false,
    flush = false,
    height,
    colorIndex = 0,
    showAnchorLegend = true,
    markerOnly = false,
    className = '',
}) => {
    const { t } = useTranslation();
    const svgH = height ?? (compact ? 280 : 360);
    const [zoomIndex, setZoomIndex] = useState<number>(DEFAULT_ZOOM_INDEX);

    const circlesKey = serializeCirclesKey(circles);
    useEffect(() => {
        setZoomIndex(DEFAULT_ZOOM_INDEX);
    }, [circlesKey]);

    const zoomFactor = ZOOM_STEPS[zoomIndex] ?? 1;

    const { projection, borderPaths, visibleCities } = useMemo(() => {
        const aspect = SVG_W / svgH;
        const baseVp = computeViewportForCircles(circles, originAnchors, aspect);
        const vp = zoomGeoViewport(baseVp, zoomFactor, aspect);
        const proj = projectGeoViewport(vp, SVG_W, svgH);
        const borders = getVisibleWorldBorderPaths(vp, proj.project);
        const maxLabels = zoomFactor > 1 ? (compact ? 10 : 12) : compact ? 8 : 10;
        const cities = getVisibleOfflineCities(proj, maxLabels);
        return { projection: proj, borderPaths: borders, visibleCities: cities };
    }, [circles, originAnchors, svgH, compact, zoomFactor]);

    if (circles.length === 0) {
        return null;
    }

    const latSpan = projection.viewport.latMax - projection.viewport.latMin;
    const canZoomIn = zoomIndex < ZOOM_STEPS.length - 1 && latSpan > MIN_ZOOM_LAT_SPAN + 1e-4;
    const canZoomOut = zoomIndex > 0 && latSpan < MAX_ZOOM_LAT_SPAN - 1e-4;

    const scaleLabel = `${projection.scaleBarKm} km`;
    const scaleBarPx = Math.max(24, Math.min(180, projection.kmToPx(projection.scaleBarKm)));
    const minLabelWidth = Math.ceil(scaleLabel.length * 14 + 12);
    const pillPadX = 12;
    const pillH = 42;
    const pillW = Math.max(scaleBarPx, minLabelWidth) + pillPadX * 2;
    const pillX = 10;
    const pillY = svgH - pillH - 10;
    const barY = pillY + 35;
    const barStartX = pillX + (pillW - scaleBarPx) / 2;
    const barEndX = barStartX + scaleBarPx;

    const hasVisibleAnchor = originAnchors.some((a) => a !== null);

    return (
        <div className={`space-y-1.5 ${className}`} data-testid="offline-geo-map-preview">
            <div
                className={
                    flush
                        ? 'relative w-full border-t border-theme-subtle bg-slate-100/80 overflow-hidden'
                        : `relative w-full ${compact ? 'max-w-[560px] mx-auto' : 'max-w-[640px] mx-auto'} rounded-xl overflow-hidden border border-theme-subtle bg-slate-100/80`
                }
            >
                {/* Compact overlay zoom controls (no wheel/drag scroll hijacking) */}
                <div className="absolute top-2 left-2 z-10 flex items-center gap-1 bg-white/90 backdrop-blur-xs border border-slate-200 rounded-lg p-0.5 shadow-2xs">
                    <button
                        type="button"
                        data-testid="geo-map-zoom-in"
                        disabled={!canZoomIn}
                        onClick={() => setZoomIndex((idx) => Math.min(ZOOM_STEPS.length - 1, idx + 1))}
                        aria-label={t('profile.geo.zoomIn', 'Hineinzoomen')}
                        title={t('profile.geo.zoomIn', 'Hineinzoomen')}
                        className="p-1 sm:p-1.5 rounded-md text-slate-700 hover:bg-slate-100 disabled:opacity-35 disabled:cursor-not-allowed cursor-pointer transition-colors"
                    >
                        <Plus size={14} />
                    </button>
                    <button
                        type="button"
                        data-testid="geo-map-zoom-out"
                        disabled={!canZoomOut}
                        onClick={() => setZoomIndex((idx) => Math.max(0, idx - 1))}
                        aria-label={t('profile.geo.zoomOut', 'Herauszoomen')}
                        title={t('profile.geo.zoomOut', 'Herauszoomen')}
                        className="p-1 sm:p-1.5 rounded-md text-slate-700 hover:bg-slate-100 disabled:opacity-35 disabled:cursor-not-allowed cursor-pointer transition-colors"
                    >
                        <Minus size={14} />
                    </button>
                    {zoomIndex !== DEFAULT_ZOOM_INDEX && (
                        <button
                            type="button"
                            data-testid="geo-map-zoom-reset"
                            onClick={() => setZoomIndex(DEFAULT_ZOOM_INDEX)}
                            aria-label={t('profile.geo.zoomReset', 'Ansicht zurücksetzen')}
                            title={t('profile.geo.zoomReset', 'Ansicht zurücksetzen')}
                            className="p-1 sm:p-1.5 rounded-md text-theme-primary hover:bg-theme-primary/10 cursor-pointer transition-colors"
                        >
                            <LocateFixed size={14} />
                        </button>
                    )}
                </div>

                {/* Auto-sizing offline badge overlay */}
                <span
                    data-testid="geo-map-offline-badge"
                    className="pointer-events-none absolute top-2 right-2 z-10 px-2 py-0.5 sm:px-2.5 sm:py-1 rounded-lg bg-white/90 backdrop-blur-xs border border-slate-200 text-[11px] sm:text-xs font-semibold text-slate-600 shadow-2xs leading-tight"
                >
                    {t('profile.geo.offlineBadge', '100 % offline')}
                </span>

                <svg
                    viewBox={`0 0 ${SVG_W} ${svgH}`}
                    className="w-full h-auto block select-none"
                    role="img"
                    aria-label={t('profile.geo.mapAriaLabel', 'Offline-Vorschaukarte deiner gewählten Regionen')}
                >
                    <rect x="0" y="0" width={SVG_W} height={svgH} fill="#e0f2fe" fillOpacity="0.45" />

                    {/* Landmass polygons */}
                    <g>
                        {borderPaths.map((d, idx) => (
                            <path
                                key={idx}
                                d={d}
                                fill="#ffffff"
                                fillOpacity="0.92"
                                stroke="#cbd5e1"
                                strokeWidth="1"
                            />
                        ))}
                    </g>

                    {/* Active geo circles */}
                    <g>
                        {circles.map((circle, idx) => {
                            const palette = GEO_CIRCLE_PALETTE[(idx + colorIndex) % GEO_CIRCLE_PALETTE.length];
                            const [cx, cy] = projection.project(
                                circle.lat,
                                unwrapLonForViewport(circle.lon, projection.viewport),
                            );
                            const rPx = Math.max(4, projection.kmToPx(circle.radiusKm));
                            const radiusText = `${circle.radiusKm} km`;
                            const radiusLabelHalfW = radiusText.length * 7 + 10;
                            const labelX = Math.max(
                                radiusLabelHalfW + 8,
                                Math.min(SVG_W - radiusLabelHalfW - 8, cx + rPx * 0.52),
                            );
                            const labelY = cy - 10 < 34 ? cy + 24 : cy - 10;
                            if (markerOnly) {
                                return (
                                    <g key={`${circle.lat}:${circle.lon}:${idx}`} data-testid="geo-map-marker-only">
                                        <circle
                                            cx={cx.toFixed(1)}
                                            cy={cy.toFixed(1)}
                                            r="14"
                                            fill={palette.fill}
                                            stroke={palette.stroke}
                                            strokeWidth="2"
                                        />
                                        <circle
                                            cx={cx.toFixed(1)}
                                            cy={cy.toFixed(1)}
                                            r="5"
                                            fill={palette.stroke}
                                            stroke="#ffffff"
                                            strokeWidth="2"
                                        />
                                    </g>
                                );
                            }
                            return (
                                <g key={`${circle.lat}:${circle.lon}:${circle.radiusKm}:${idx}`}>
                                    <circle
                                        cx={cx.toFixed(1)}
                                        cy={cy.toFixed(1)}
                                        r={rPx.toFixed(1)}
                                        fill={palette.fill}
                                        stroke={palette.stroke}
                                        strokeWidth="2.5"
                                    />
                                    <circle cx={cx.toFixed(1)} cy={cy.toFixed(1)} r="4" fill={palette.stroke} />
                                    <line
                                        x1={cx.toFixed(1)}
                                        y1={cy.toFixed(1)}
                                        x2={(cx + rPx).toFixed(1)}
                                        y2={cy.toFixed(1)}
                                        stroke={palette.stroke}
                                        strokeWidth="2"
                                        strokeDasharray="4 3"
                                    />
                                    <text
                                        data-testid="geo-map-radius-label"
                                        x={labelX.toFixed(1)}
                                        y={labelY.toFixed(1)}
                                        textAnchor="middle"
                                        fill={palette.stroke}
                                        fontSize="22"
                                        fontWeight="700"
                                        paintOrder="stroke"
                                        stroke="#ffffff"
                                        strokeWidth="4.5"
                                        strokeLinejoin="round"
                                    >
                                        {radiusText}
                                    </text>
                                </g>
                            );
                        })}
                    </g>

                    {/* Reference cities (collision-filtered) */}
                    <g>
                        {visibleCities.map(({ city, x, y, textAnchor }) => {
                            const fontSize = getOfflineCityFontSize(city.tier);
                            const textX = textAnchor === 'end' ? x - 7 : x + 7;
                            const textY = y + Math.round(fontSize * 0.34);
                            return (
                                <g key={`${city.name}-${city.countryCode}-${city.lat}-${city.lon}`}>
                                    <circle
                                        cx={x.toFixed(1)}
                                        cy={y.toFixed(1)}
                                        r="3.5"
                                        fill="#334155"
                                        fillOpacity="0.85"
                                        stroke="#ffffff"
                                        strokeWidth="1.5"
                                    />
                                    <text
                                        data-testid="geo-map-city-label"
                                        x={textX.toFixed(1)}
                                        y={textY.toFixed(1)}
                                        textAnchor={textAnchor}
                                        fill="#0f172a"
                                        fillOpacity="0.95"
                                        fontSize={String(fontSize)}
                                        fontWeight={city.tier === 1 ? '700' : '600'}
                                        paintOrder="stroke"
                                        stroke="#ffffff"
                                        strokeWidth="4.5"
                                        strokeLinejoin="round"
                                    >
                                        {city.name}
                                    </text>
                                </g>
                            );
                        })}
                    </g>

                    {/* Ephemeral origin anchors (shown locally during editing only) */}
                    <g>
                        {originAnchors.map((anchor, idx) => {
                            if (!anchor) return null;
                            const [ax, ay] = projection.project(
                                anchor.lat,
                                unwrapLonForViewport(anchor.lon, projection.viewport),
                            );
                            return (
                                <g key={`anchor-${idx}`}>
                                    <circle
                                        cx={ax.toFixed(1)}
                                        cy={ay.toFixed(1)}
                                        r="7"
                                        fill="rgba(217, 119, 6, 0.2)"
                                        stroke="#d97706"
                                        strokeWidth="2"
                                        strokeDasharray="3 2.2"
                                    />
                                    <circle cx={ax.toFixed(1)} cy={ay.toFixed(1)} r="3" fill="#d97706" />
                                </g>
                            );
                        })}
                    </g>

                    {/* Dynamic scale bar */}
                    <g>
                        <rect
                            data-testid="geo-map-scale-pill"
                            x={pillX}
                            y={pillY}
                            width={pillW.toFixed(1)}
                            height={pillH}
                            rx="7"
                            fill="#ffffff"
                            fillOpacity="0.92"
                            stroke="#cbd5e1"
                            strokeWidth="1"
                        />
                        <path
                            d={`M${barStartX.toFixed(1)},${barY - 5} L${barStartX.toFixed(1)},${barY} L${barEndX.toFixed(1)},${barY} L${barEndX.toFixed(1)},${barY - 5}`}
                            fill="none"
                            stroke="#0f172a"
                            strokeWidth="2.5"
                            strokeLinecap="square"
                        />
                        <text
                            data-testid="geo-map-scale-label"
                            x={(pillX + pillW / 2).toFixed(1)}
                            y={pillY + 25}
                            textAnchor="middle"
                            fill="#0f172a"
                            fontSize="22"
                            fontWeight="700"
                        >
                            {scaleLabel}
                        </text>
                    </g>
                </svg>
            </div>

            {showAnchorLegend && hasVisibleAnchor && (
                <p className="text-[11px] text-theme-light flex items-center gap-1.5">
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
    );
};

export const OfflineGeoMapPreview = React.memo(
    OfflineGeoMapPreviewImpl,
    (prev, next) =>
        prev.compact === next.compact &&
        prev.flush === next.flush &&
        prev.height === next.height &&
        prev.colorIndex === next.colorIndex &&
        prev.showAnchorLegend === next.showAnchorLegend &&
        prev.markerOnly === next.markerOnly &&
        prev.className === next.className &&
        serializeCirclesKey(prev.circles) === serializeCirclesKey(next.circles) &&
        serializeAnchorsKey(prev.originAnchors) === serializeAnchorsKey(next.originAnchors),
);
