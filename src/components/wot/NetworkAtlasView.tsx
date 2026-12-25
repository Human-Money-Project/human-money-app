// src/components/wot/NetworkAtlasView.tsx
import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ChevronRight, Minus, Plus, RotateCcw, Search, X } from 'lucide-react';
import { wotService } from '../../services/wotService';
import type {
    WotNetworkEdgeDto,
    WotNetworkGraphDto,
    WotNodeDetailsDto,
    WotPathMatchDto,
} from '../../types';
import { PageLayout } from '../ui/PageLayout';
import { PageEmptyState, PageLoadingState } from '../ui/PageState';
import {
    ATLAS_CX,
    ATLAS_CY,
    ATLAS_DIM_OPACITY,
    ATLAS_VIEW_H,
    ATLAS_VIEW_W,
    AUTO_CANVAS_NODE_THRESHOLD,
    MUTUAL_BRIDGE_COLOR,
    PRIMARY_PATH_COLOR,
    TRUST_LEVEL_COLORS,
    buildInitialAtlasPositions,
    nodeColorFor,
    ringRadiusFor,
    shouldStopPhysics,
    stepAtlasPhysics,
    type PositionedAtlasNode,
} from './networkAtlasPhysics';

export interface NetworkAtlasViewProps {
    onBack?: () => void;
    initialTargetKey?: string;
}

function edgeKey(a: number, b: number): string {
    return a < b ? `${a}-${b}` : `${b}-${a}`;
}

function displayLabel(
    node: { isKnownContact: boolean; displayName?: string | null; shortId: string; distance?: number },
    selfLabel: string,
): string {
    if (node.distance === 0 || node.shortId === 'self') return selfLabel;
    if (node.isKnownContact && node.displayName) return node.displayName;
    return node.shortId;
}

function nodeRadiusFor(distance: number, total: number): number {
    if (distance === 0) return 18;
    if (distance === 1) return total > 220 ? 7.4 : total > 60 ? 8.8 : 11;
    if (distance === 2) return total > 220 ? 4.1 : total > 60 ? 5.4 : 7.6;
    return total > 220 ? 3.2 : total > 60 ? 4.3 : 6.4;
}

export const NetworkAtlasView: React.FC<NetworkAtlasViewProps> = ({
    onBack,
    initialTargetKey,
}) => {
    const { t } = useTranslation();
    const selfLabel = t('wotAtlas.selfLabel', 'Du');

    const [maxDepth, setMaxDepth] = useState<number>(2);
    const [showAllEdges, setShowAllEdges] = useState<boolean>(false);
    const [unlimitedNodes, setUnlimitedNodes] = useState<boolean>(false);
    const [showMutual, setShowMutual] = useState<boolean>(true);
    const [drawerOpen, setDrawerOpen] = useState<boolean>(false);

    const [graph, setGraph] = useState<WotNetworkGraphDto | null>(null);
    const [isLoading, setIsLoading] = useState<boolean>(true);
    const [errorMsg, setErrorMsg] = useState<string | null>(null);

    const [selectedKey, setSelectedKey] = useState<string | null>(initialTargetKey ?? null);
    const [details, setDetails] = useState<WotNodeDetailsDto | null>(null);
    const [searchQuery, setSearchQuery] = useState<string>('');
    const [searchMatches, setSearchMatches] = useState<WotPathMatchDto[]>([]);
    const [isSearchOpen, setIsSearchOpen] = useState<boolean>(false);

    const [zoom, setZoom] = useState<number>(1);
    const [pan, setPan] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
    const [renderVersion, setRenderVersion] = useState<number>(0);

    const positionsRef = useRef<PositionedAtlasNode[]>([]);
    const activeEdgesRef = useRef<WotNetworkEdgeDto[]>([]);
    const keyToIdxRef = useRef<Map<string, number>>(new Map());
    const viewportRef = useRef<HTMLDivElement | null>(null);
    const canvasRef = useRef<HTMLCanvasElement | null>(null);
    const svgRef = useRef<SVGSVGElement | null>(null);
    const physicsRafRef = useRef<number | null>(null);
    const physicsStartRef = useRef<number>(0);
    const draggedIdxRef = useRef<number | null>(null);
    const dragStateRef = useRef<
        | { mode: 'node'; idx: number; startX: number; startY: number; moved: boolean }
        | { mode: 'pan'; startX: number; startY: number; panX: number; panY: number; moved: boolean }
        | null
    >(null);
    const justDraggedRef = useRef<boolean>(false);
    const loadSeqRef = useRef<number>(0);
    const searchSeqRef = useRef<number>(0);
    const drawCanvasRef = useRef<() => void>(() => {});
    const useCanvasRef = useRef<boolean>(false);
    const selectedKeyRef = useRef<string | null>(selectedKey);
    selectedKeyRef.current = selectedKey;

    const stopPhysics = useCallback(() => {
        if (physicsRafRef.current !== null) {
            cancelAnimationFrame(physicsRafRef.current);
            physicsRafRef.current = null;
        }
    }, []);

    const trustLabel = useCallback(
        (level: number) => {
            if (level >= 3) return t('contacts.trustLevelClose', 'Eng vertraut');
            if (level === 2) return t('contacts.trustLevelFriend', 'Freund');
            return t('contacts.trustLevelAcquaintance', 'Bekannt');
        },
        [t],
    );

    const visibleEdges = useMemo(() => {
        if (!graph) return [];
        const base = showAllEdges ? graph.edges : graph.edges.filter((e) => e.isTree);
        const keyMap = keyToIdxRef.current;
        if (!details || details.path.length === 0) return base;
        const result = base.slice();
        const present = new Set(result.map((e) => edgeKey(e.fromIdx, e.toIdx)));
        let prevIdx = 0;
        for (const step of details.path) {
            const idx = keyMap.get(step.nodeKey);
            if (idx !== undefined && !present.has(edgeKey(prevIdx, idx))) {
                result.push({ fromIdx: prevIdx, toIdx: idx, level: step.edgeLevel, isTree: false });
                present.add(edgeKey(prevIdx, idx));
            }
            if (idx !== undefined) prevIdx = idx;
        }
        return result;
    }, [graph, showAllEdges, details]);

    activeEdgesRef.current = visibleEdges;

    const highlightSets = useMemo(() => {
        const pathNodeIdx = new Set<number>();
        const pathEdgeKeys = new Set<string>();
        const mutualNodeIdx = new Set<number>();
        const mutualEdges: Array<{ from: number; to: number }> = [];
        const keyMap = keyToIdxRef.current;

        if (details && details.path.length > 0) {
            pathNodeIdx.add(0);
            let prev = 0;
            for (const step of details.path) {
                const idx = keyMap.get(step.nodeKey);
                if (idx !== undefined) {
                    pathNodeIdx.add(idx);
                    pathEdgeKeys.add(edgeKey(prev, idx));
                    prev = idx;
                }
            }

            if (showMutual && details.distance <= 2) {
                const targetIdx = keyMap.get(details.nodeKey);
                for (const m of details.mutualContacts) {
                    const mIdx = keyMap.get(m.nodeKey);
                    if (mIdx === undefined || targetIdx === undefined) continue;
                    if (!m.onShortestPath) {
                        mutualNodeIdx.add(mIdx);
                        mutualEdges.push({ from: 0, to: mIdx });
                    }
                    if (!pathEdgeKeys.has(edgeKey(mIdx, targetIdx))) {
                        mutualEdges.push({ from: mIdx, to: targetIdx });
                    }
                }
            }
        }

        return { pathNodeIdx, pathEdgeKeys, mutualNodeIdx, mutualEdges };
    }, [details, showMutual]);

    const useCanvas = (graph?.nodes.length ?? 0) > AUTO_CANVAS_NODE_THRESHOLD;

    const drawCanvas = useCallback(() => {
        const canvas = canvasRef.current;
        const viewport = viewportRef.current;
        if (!canvas || !viewport || !useCanvas) return;

        const rect = viewport.getBoundingClientRect();
        const dpr = window.devicePixelRatio || 1;
        const cssW = Math.max(280, rect.width);
        const cssH = Math.max(300, rect.height);
        if (canvas.width !== Math.round(cssW * dpr) || canvas.height !== Math.round(cssH * dpr)) {
            canvas.width = Math.round(cssW * dpr);
            canvas.height = Math.round(cssH * dpr);
        }

        const ctx = canvas.getContext('2d');
        if (!ctx) return;
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        ctx.clearRect(0, 0, cssW, cssH);

        const fitScale = Math.min(cssW / ATLAS_VIEW_W, cssH / ATLAS_VIEW_H);
        const offsetX = (cssW - ATLAS_VIEW_W * fitScale) / 2;
        const offsetY = (cssH - ATLAS_VIEW_H * fitScale) / 2;

        ctx.save();
        ctx.translate(offsetX + (ATLAS_CX + pan.x) * fitScale, offsetY + (ATLAS_CY + pan.y) * fitScale);
        ctx.scale(fitScale * zoom, fitScale * zoom);
        ctx.translate(-ATLAS_CX, -ATLAS_CY);

        const nodes = positionsRef.current;
        const edges = activeEdgesRef.current;
        const hasPath = highlightSets.pathNodeIdx.size > 0;
        const total = nodes.length;

        // Concentric guide rings
        for (let d = 1; d <= maxDepth; d++) {
            const rad = ringRadiusFor(d);
            ctx.beginPath();
            ctx.arc(ATLAS_CX, ATLAS_CY, rad, 0, Math.PI * 2);
            ctx.setLineDash(d === 1 ? [] : [4, 5]);
            ctx.strokeStyle = d === 1 ? '#cfe3db' : '#dfdcd2';
            ctx.lineWidth = d === 1 ? 1.25 : 1;
            ctx.globalAlpha = hasPath ? 0.55 : 1;
            ctx.stroke();
            ctx.setLineDash([]);
        }

        // Base edges
        const baseOpacity = showAllEdges ? 0.14 : 0.36;
        ctx.globalAlpha = hasPath ? Math.min(ATLAS_DIM_OPACITY * 0.65, baseOpacity) : baseOpacity;
        ctx.lineWidth = 0.8;
        ctx.strokeStyle = '#94a3b8';
        ctx.beginPath();
        for (const e of edges) {
            if (highlightSets.pathEdgeKeys.has(edgeKey(e.fromIdx, e.toIdx))) continue;
            const a = nodes[e.fromIdx];
            const b = nodes[e.toIdx];
            if (!a || !b || a.distance === 0 || b.distance === 0) continue;
            ctx.moveTo(a.x, a.y);
            ctx.lineTo(b.x, b.y);
        }
        ctx.stroke();

        for (const e of edges) {
            if (highlightSets.pathEdgeKeys.has(edgeKey(e.fromIdx, e.toIdx))) continue;
            const a = nodes[e.fromIdx];
            const b = nodes[e.toIdx];
            if (!a || !b || (a.distance !== 0 && b.distance !== 0)) continue;
            ctx.beginPath();
            ctx.strokeStyle = TRUST_LEVEL_COLORS[e.level] ?? TRUST_LEVEL_COLORS[1];
            ctx.moveTo(a.x, a.y);
            ctx.lineTo(b.x, b.y);
            ctx.stroke();
        }

        // Mutual friend bridges (violet dashed)
        if (highlightSets.mutualEdges.length > 0) {
            ctx.globalAlpha = 1;
            ctx.lineCap = 'round';
            ctx.strokeStyle = MUTUAL_BRIDGE_COLOR;
            ctx.lineWidth = 2.1;
            ctx.setLineDash([5, 4]);
            ctx.beginPath();
            for (const me of highlightSets.mutualEdges) {
                const a = nodes[me.from];
                const b = nodes[me.to];
                if (!a || !b) continue;
                ctx.moveTo(a.x, a.y);
                ctx.lineTo(b.x, b.y);
            }
            ctx.stroke();
            ctx.setLineDash([]);
        }

        // Primary shortest path (emerald solid)
        if (highlightSets.pathEdgeKeys.size > 0) {
            ctx.globalAlpha = 1;
            ctx.lineCap = 'round';
            ctx.strokeStyle = 'rgba(16,185,129,0.28)';
            ctx.lineWidth = 9;
            ctx.beginPath();
            for (const e of edges) {
                if (!highlightSets.pathEdgeKeys.has(edgeKey(e.fromIdx, e.toIdx))) continue;
                const a = nodes[e.fromIdx];
                const b = nodes[e.toIdx];
                if (!a || !b) continue;
                ctx.moveTo(a.x, a.y);
                ctx.lineTo(b.x, b.y);
            }
            ctx.stroke();

            ctx.strokeStyle = PRIMARY_PATH_COLOR;
            ctx.lineWidth = 3;
            ctx.stroke();
        }

        const targetIdx = details ? keyToIdxRef.current.get(details.nodeKey) : undefined;

        for (const n of nodes) {
            const onPath = highlightSets.pathNodeIdx.has(n.idx);
            const isMutual = highlightSets.mutualNodeIdx.has(n.idx);
            const isTarget = n.idx === targetIdx;
            const dimmed = hasPath && !onPath && !isMutual && n.distance !== 0;
            const r = nodeRadiusFor(n.distance, total);

            ctx.globalAlpha = dimmed ? ATLAS_DIM_OPACITY : 1;
            if (n.distance === 0) {
                ctx.beginPath();
                ctx.arc(n.x, n.y, r + 5, 0, Math.PI * 2);
                ctx.fillStyle = 'rgba(5,150,105,0.14)';
                ctx.fill();
                ctx.beginPath();
                ctx.arc(n.x, n.y, r, 0, Math.PI * 2);
                ctx.fillStyle = '#1e293b';
                ctx.fill();
                ctx.lineWidth = 3;
                ctx.strokeStyle = '#059669';
                ctx.stroke();
                ctx.fillStyle = '#ffffff';
                ctx.textAlign = 'center';
                ctx.textBaseline = 'middle';
                ctx.font = '700 12px ui-sans-serif, system-ui, sans-serif';
                ctx.fillText(selfLabel, n.x, n.y + 0.5);
                continue;
            }

            if (isTarget) {
                ctx.beginPath();
                ctx.arc(n.x, n.y, r + 7, 0, Math.PI * 2);
                ctx.fillStyle = 'rgba(16,185,129,0.22)';
                ctx.fill();
            }
            if (isMutual) {
                ctx.beginPath();
                ctx.arc(n.x, n.y, r + 5, 0, Math.PI * 2);
                ctx.fillStyle = 'rgba(124,58,237,0.18)';
                ctx.fill();
            }

            ctx.beginPath();
            ctx.arc(n.x, n.y, onPath || isMutual ? Math.max(r + 1.6, 6) : r, 0, Math.PI * 2);
            ctx.fillStyle = nodeColorFor(n.distance, n.trustLevel);
            ctx.fill();
            ctx.lineWidth = isTarget ? 2.6 : onPath || isMutual ? 2.1 : 0.8;
            ctx.strokeStyle = isTarget ? PRIMARY_PATH_COLOR : isMutual ? MUTUAL_BRIDGE_COLOR : '#ffffff';
            ctx.stroke();

            if (n.distance === 1 || onPath || isMutual) {
                const dx = Math.cos(n.angle);
                const dy = Math.sin(n.angle);
                ctx.textAlign = Math.abs(dx) < 0.28 ? 'center' : dx > 0 ? 'left' : 'right';
                ctx.textBaseline = 'middle';
                ctx.font = n.distance === 1 ? '600 11px ui-sans-serif, system-ui, sans-serif' : '500 9.5px ui-monospace, monospace';
                ctx.lineWidth = 3;
                ctx.strokeStyle = 'rgba(252,251,248,0.92)';
                const lbl = displayLabel(n, selfLabel);
                ctx.strokeText(lbl, n.x + dx * (r + 11), n.y + dy * (r + 11));
                ctx.fillStyle = '#1e293b';
                ctx.fillText(lbl, n.x + dx * (r + 11), n.y + dy * (r + 11));
            }
        }

        ctx.restore();
    }, [details, highlightSets, maxDepth, pan.x, pan.y, selfLabel, showAllEdges, useCanvas, zoom]);

    drawCanvasRef.current = drawCanvas;
    useCanvasRef.current = useCanvas;

    const startPhysics = useCallback(
        (startAlpha = 1) => {
            stopPhysics();
            if (positionsRef.current.length <= 1) return;
            physicsStartRef.current = performance.now();
            let alpha = startAlpha;
            let step = 0;

            const tick = () => {
                const elapsed = performance.now() - physicsStartRef.current;
                const isDragging = draggedIdxRef.current !== null;
                stepAtlasPhysics(positionsRef.current, activeEdgesRef.current, alpha, draggedIdxRef.current);

                if (isDragging) {
                    alpha = Math.max(alpha, 0.36);
                } else {
                    alpha *= 0.974;
                    step++;
                }

                if (useCanvasRef.current) {
                    drawCanvasRef.current();
                } else {
                    setRenderVersion((v) => v + 1);
                }

                if (shouldStopPhysics(elapsed, step, alpha, isDragging)) {
                    physicsRafRef.current = null;
                    return;
                }
                physicsRafRef.current = requestAnimationFrame(tick);
            };
            physicsRafRef.current = requestAnimationFrame(tick);
        },
        [stopPhysics],
    );

    // Load graph snapshot when depth or unlimited toggle changes
    useEffect(() => {
        const seq = ++loadSeqRef.current;
        setIsLoading(true);
        setErrorMsg(null);
        stopPhysics();

        wotService
            .getNetworkGraph(maxDepth, unlimitedNodes)
            .then((data) => {
                if (seq !== loadSeqRef.current) return;
                const keyMap = new Map<string, number>();
                data.nodes.forEach((n, idx) => keyMap.set(n.nodeKey, idx));
                keyToIdxRef.current = keyMap;
                positionsRef.current = buildInitialAtlasPositions(data.nodes, data.edges);
                setGraph(data);
                setIsLoading(false);
                const activeKey = selectedKeyRef.current;
                if (activeKey && !keyMap.has(activeKey)) {
                    setSelectedKey(null);
                    setDetails(null);
                    setDrawerOpen(false);
                }
            })
            .catch((err) => {
                if (seq !== loadSeqRef.current) return;
                setErrorMsg(err instanceof Error ? err.message : String(err));
                setIsLoading(false);
            });
    }, [maxDepth, unlimitedNodes, stopPhysics]);

    // Kick off self-stopping physics whenever graph or edge mode updates
    useEffect(() => {
        if (!graph || graph.nodes.length <= 1) return;
        startPhysics(1);
        return () => stopPhysics();
    }, [graph, showAllEdges, startPhysics, stopPhysics]);

    // Keep Canvas strictly cleared when switching back to SVG, and redraw on state changes
    useEffect(() => {
        if (useCanvas) {
            if (svgRef.current) svgRef.current.innerHTML = '';
            drawCanvas();
        } else if (canvasRef.current) {
            const ctx = canvasRef.current.getContext('2d');
            if (ctx) ctx.clearRect(0, 0, canvasRef.current.width, canvasRef.current.height);
        }
    }, [useCanvas, drawCanvas, renderVersion, drawerOpen]);

    // Fetch node details (shortest path + mutual direct contacts) when selection changes
    useEffect(() => {
        if (!selectedKey || selectedKey === 'self') {
            setDetails(null);
            return;
        }
        let cancelled = false;
        wotService
            .getNodeDetails(selectedKey, Math.max(maxDepth, 3))
            .then((res) => {
                if (!cancelled) setDetails(res);
            })
            .catch(() => {
                if (!cancelled) setDetails(null);
            });
        return () => {
            cancelled = true;
        };
    }, [selectedKey, maxDepth]);

    // Search local contacts & short IDs via Rust backend
    useEffect(() => {
        const q = searchQuery.trim();
        if (!q) {
            setSearchMatches([]);
            return;
        }
        const seq = ++searchSeqRef.current;
        const timer = window.setTimeout(() => {
            wotService
                .findPath(q, 3)
                .then((res) => {
                    if (seq === searchSeqRef.current) setSearchMatches(res);
                })
                .catch(() => {
                    if (seq === searchSeqRef.current) setSearchMatches([]);
                });
        }, 120);
        return () => window.clearTimeout(timer);
    }, [searchQuery]);

    // Resize redraw for Canvas
    useEffect(() => {
        const onResize = () => {
            if (useCanvas) drawCanvas();
        };
        window.addEventListener('resize', onResize);
        return () => window.removeEventListener('resize', onResize);
    }, [useCanvas, drawCanvas]);

    const clientToWorld = (clientX: number, clientY: number) => {
        const rect = viewportRef.current?.getBoundingClientRect();
        if (!rect) return { x: ATLAS_CX, y: ATLAS_CY };
        const fitScale = Math.min(rect.width / ATLAS_VIEW_W, rect.height / ATLAS_VIEW_H);
        const offsetX = (rect.width - ATLAS_VIEW_W * fitScale) / 2;
        const offsetY = (rect.height - ATLAS_VIEW_H * fitScale) / 2;
        return {
            x: ((clientX - rect.left - offsetX) / fitScale - (ATLAS_CX + pan.x)) / zoom + ATLAS_CX,
            y: ((clientY - rect.top - offsetY) / fitScale - (ATLAS_CY + pan.y)) / zoom + ATLAS_CY,
        };
    };

    const hitTestCanvas = (clientX: number, clientY: number): PositionedAtlasNode | null => {
        const p = clientToWorld(clientX, clientY);
        const nodes = positionsRef.current;
        let best: PositionedAtlasNode | null = null;
        let bestDist = Infinity;
        for (const n of nodes) {
            const hitR = Math.max(9 / zoom, nodeRadiusFor(n.distance, nodes.length) + 4);
            const d = Math.hypot(n.x - p.x, n.y - p.y);
            if (d <= hitR && d < bestDist) {
                best = n;
                bestDist = d;
            }
        }
        return best;
    };

    const handleSelectKey = (key: string | null) => {
        if (!key || key === 'self') {
            setSelectedKey(null);
            setDetails(null);
            setDrawerOpen(false);
            return;
        }
        setSelectedKey(key);
        setIsSearchOpen(false);
        const idx = keyToIdxRef.current.get(key);
        if (idx !== undefined) {
            const node = positionsRef.current[idx];
            if (node) setSearchQuery(displayLabel(node, selfLabel));
        }
    };

    const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
        if (e.button !== 0) return;
        let hitIdx: number | null = null;
        if (!useCanvas) {
            const target = (e.target as HTMLElement).closest?.('[data-node-idx]');
            if (target) hitIdx = Number(target.getAttribute('data-node-idx'));
        } else {
            const hit = hitTestCanvas(e.clientX, e.clientY);
            if (hit) hitIdx = hit.idx;
        }

        if (hitIdx !== null && positionsRef.current[hitIdx]?.distance !== 0) {
            draggedIdxRef.current = hitIdx;
            dragStateRef.current = {
                mode: 'node',
                idx: hitIdx,
                startX: e.clientX,
                startY: e.clientY,
                moved: false,
            };
            return;
        }

        dragStateRef.current = {
            mode: 'pan',
            startX: e.clientX,
            startY: e.clientY,
            panX: pan.x,
            panY: pan.y,
            moved: false,
        };
    };

    const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
        const drag = dragStateRef.current;
        if (!drag) return;
        if (Math.abs(e.clientX - drag.startX) > 4 || Math.abs(e.clientY - drag.startY) > 4) {
            drag.moved = true;
        }
        if (!drag.moved) return;

        if (drag.mode === 'node') {
            const p = clientToWorld(e.clientX, e.clientY);
            const n = positionsRef.current[drag.idx];
            if (n) {
                n.x = p.x;
                n.y = p.y;
                n.angle = Math.atan2(n.y - ATLAS_CY, n.x - ATLAS_CX);
                n.radius = Math.hypot(n.x - ATLAS_CX, n.y - ATLAS_CY);
                n.vx = 0;
                n.vy = 0;
                if (physicsRafRef.current === null) {
                    startPhysics(0.5);
                }
            }
            return;
        }

        const rect = viewportRef.current?.getBoundingClientRect();
        if (!rect) return;
        const fitScale = Math.min(rect.width / ATLAS_VIEW_W, rect.height / ATLAS_VIEW_H);
        setPan({
            x: drag.panX + (e.clientX - drag.startX) / fitScale,
            y: drag.panY + (e.clientY - drag.startY) / fitScale,
        });
    };

    const handlePointerUp = () => {
        const drag = dragStateRef.current;
        if (!drag) return;
        dragStateRef.current = null;
        if (drag.mode === 'node') {
            draggedIdxRef.current = null;
            if (drag.moved) {
                // Re-cool cleanly for <= 2s after dragging ends
                startPhysics(0.45);
            }
        }
        if (drag.moved) {
            justDraggedRef.current = true;
            window.setTimeout(() => {
                justDraggedRef.current = false;
            }, 30);
        }
    };

    const nodes = positionsRef.current;
    const hasPath = highlightSets.pathNodeIdx.size > 0;
    const targetIdx = details ? keyToIdxRef.current.get(details.nodeKey) : undefined;
    const mutualCount = details && details.distance <= 2 ? details.mutualContacts.length : 0;

    return (
        <PageLayout
            title={t('wotAtlas.title', 'Netzwerk-Atlas')}
            description={t(
                'wotAtlas.description',
                'Dein lokales Vertrauensnetz — ruhig erkunden, niemand Fremdes wird offengelegt.',
            )}
            onBack={onBack}
            maxWidth="6xl"
            actions={
                graph && (
                    <span className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-full bg-white border border-theme-subtle text-xs font-semibold text-theme-secondary tabular-nums">
                        <span className="w-2 h-2 rounded-full bg-emerald-600" />
                        {t('wotAtlas.reachableBadge', {
                            count: graph.totalReachable,
                            defaultValue: `${graph.totalReachable} erreichbar`,
                        })}
                    </span>
                )
            }
        >
            <div className="bg-white border border-theme-subtle rounded-2xl shadow-sm overflow-hidden flex flex-col">
                {/* Toolbar */}
                <div className="flex flex-wrap items-center gap-2.5 px-3.5 py-2.5 border-b border-theme-subtle bg-stone-50/60">
                    <div className="relative flex-1 min-w-[200px] max-w-xs">
                        <Search
                            size={14}
                            className="absolute left-3 top-1/2 -translate-y-1/2 text-theme-light pointer-events-none"
                        />
                        <input
                            type="search"
                            value={searchQuery}
                            onFocus={() => setIsSearchOpen(true)}
                            onChange={(e) => {
                                setSearchQuery(e.target.value);
                                setIsSearchOpen(true);
                            }}
                            placeholder={t('wotAtlas.searchPlaceholder', 'Name oder ID suchen…')}
                            className="w-full h-9 pl-8 pr-8 rounded-full border border-theme-subtle bg-white text-xs text-theme-primary outline-none focus:border-emerald-500"
                        />
                        {(searchQuery || selectedKey) && (
                            <button
                                type="button"
                                aria-label={t('contacts.clearSearch', 'Suche löschen')}
                                onClick={() => {
                                    setSearchQuery('');
                                    handleSelectKey(null);
                                }}
                                className="absolute right-2 top-1/2 -translate-y-1/2 p-1 rounded-full text-theme-light hover:bg-stone-100"
                            >
                                <X size={13} />
                            </button>
                        )}
                        {isSearchOpen && searchQuery.trim() && (
                            <div className="absolute left-0 right-0 top-10 z-30 bg-white border border-theme-subtle rounded-xl shadow-lg p-1 max-h-60 overflow-y-auto">
                                {searchMatches.length === 0 ? (
                                    <div className="px-3 py-2 text-xs text-theme-light">
                                        {t('wotAtlas.searchEmpty', 'Nichts gefunden.')}
                                    </div>
                                ) : (
                                    searchMatches.map((m) => (
                                        <button
                                            key={m.nodeKey}
                                            type="button"
                                            onClick={() => {
                                                if (m.distance > maxDepth) setMaxDepth(m.distance);
                                                handleSelectKey(m.nodeKey);
                                            }}
                                            className="w-full flex items-center justify-between gap-2 px-2.5 py-2 rounded-lg text-left text-xs hover:bg-stone-100 cursor-pointer"
                                        >
                                            <span className="flex items-center gap-2">
                                                <span
                                                    className="w-2 h-2 rounded-full shrink-0"
                                                    style={{ backgroundColor: nodeColorFor(m.distance, m.trustLevel) }}
                                                />
                                                <span className="font-semibold text-theme-primary">
                                                    {displayLabel(m, selfLabel)}
                                                </span>
                                            </span>
                                            <span className="text-[11px] text-theme-light">
                                                {m.distance === 1
                                                    ? trustLabel(m.trustLevel)
                                                    : t('wotAtlas.ringLabel', { depth: m.distance, defaultValue: `Ebene ${m.distance}` })}
                                            </span>
                                        </button>
                                    ))
                                )}
                            </div>
                        )}
                    </div>

                    <div
                        className="inline-flex rounded-full bg-stone-100 border border-theme-subtle p-0.5 gap-0.5"
                        role="group"
                        aria-label={t('wotAtlas.depthLabel', 'Sichtbare Ebenen')}
                    >
                        {[1, 2, 3].map((d) => (
                            <button
                                key={d}
                                type="button"
                                aria-pressed={maxDepth === d}
                                onClick={() => setMaxDepth(d)}
                                className={`px-3 py-1 rounded-full text-xs font-medium cursor-pointer transition-all ${
                                    maxDepth === d
                                        ? 'bg-white text-theme-primary font-semibold shadow-xs'
                                        : 'text-theme-light hover:text-theme-primary'
                                }`}
                            >
                                {t('wotAtlas.ringLabel', { depth: d, defaultValue: `Ebene ${d}` })}
                            </button>
                        ))}
                    </div>

                    <div className="flex-1" />

                    <button
                        type="button"
                        data-testid="atlas-mutual-toggle"
                        aria-pressed={showMutual}
                        onClick={() => setShowMutual((prev) => !prev)}
                        className={`inline-flex items-center gap-1.5 h-8 px-3 rounded-full text-xs font-medium border cursor-pointer transition-all ${
                            showMutual
                                ? 'bg-violet-50 border-violet-500 text-violet-800 font-semibold'
                                : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/30'
                        }`}
                    >
                        <span className="w-3 border-t-2 border-dashed border-violet-600" aria-hidden="true" />
                        <span>{t('wotAtlas.mutualToggle', 'Gemeinsame')}</span>
                    </button>

                    <button
                        type="button"
                        data-testid="atlas-all-edges-toggle"
                        aria-pressed={showAllEdges}
                        onClick={() => setShowAllEdges((prev) => !prev)}
                        className={`h-8 px-3 rounded-full text-xs font-medium border cursor-pointer transition-all ${
                            showAllEdges
                                ? 'bg-stone-200 border-stone-300 text-theme-primary font-semibold'
                                : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/30'
                        }`}
                    >
                        {t('wotAtlas.allConnections', 'Alle Verbindungen')}
                    </button>

                    <button
                        type="button"
                        data-testid="atlas-unlimited-toggle"
                        aria-pressed={unlimitedNodes}
                        onClick={() => setUnlimitedNodes((prev) => !prev)}
                        className={`h-8 px-3 rounded-full text-xs font-medium border cursor-pointer transition-all ${
                            unlimitedNodes
                                ? 'bg-stone-200 border-stone-300 text-theme-primary font-semibold'
                                : 'bg-white border-theme-subtle text-theme-secondary hover:border-theme-primary/30'
                        }`}
                    >
                        {t('wotAtlas.showAllNodes', 'Alle zeigen')}
                    </button>
                </div>

                {/* Body: full-width graph + opt-in drawer */}
                <div
                    className={`grid flex-1 min-h-[540px] ${
                        drawerOpen && details ? 'grid-cols-1 lg:grid-cols-[minmax(0,1fr)_320px]' : 'grid-cols-1'
                    }`}
                >
                    <div
                        ref={viewportRef}
                        onPointerDown={handlePointerDown}
                        onPointerMove={handlePointerMove}
                        onPointerUp={handlePointerUp}
                        onPointerLeave={handlePointerUp}
                        onWheel={(e) => {
                            e.preventDefault();
                            setZoom((z) => Math.max(0.55, Math.min(4.2, z * (e.deltaY < 0 ? 1.12 : 0.89))));
                        }}
                        className="relative w-full min-h-[520px] bg-stone-50/50 overflow-hidden touch-none select-none cursor-grab active:cursor-grabbing"
                    >
                        {isLoading ? (
                            <div className="absolute inset-0 flex items-center justify-center">
                                <PageLoadingState message={t('wotAtlas.loading', 'Lade Vertrauensnetz…')} />
                            </div>
                        ) : errorMsg ? (
                            <div className="absolute inset-0 flex items-center justify-center p-6">
                                <PageEmptyState title={t('wotAtlas.errorTitle', 'Fehler beim Laden')} description={errorMsg} />
                            </div>
                        ) : !graph || graph.nodes.length <= 1 ? (
                            <div className="absolute inset-0 flex items-center justify-center p-6">
                                <PageEmptyState
                                    title={t('wotAtlas.emptyTitle', 'Noch kein Vertrauensnetz')}
                                    description={t(
                                        'wotAtlas.emptyDesc',
                                        'Bewerte deine ersten Kontakte ab Bekannt, damit dein Netzwerk hier sichtbar wird.',
                                    )}
                                />
                            </div>
                        ) : (
                            <>
                                <svg
                                    ref={svgRef}
                                    data-testid="atlas-svg"
                                    viewBox={`0 0 ${ATLAS_VIEW_W} ${ATLAS_VIEW_H}`}
                                    style={{ display: useCanvas ? 'none' : 'block' }}
                                    className="absolute inset-0 w-full h-full"
                                    onClick={(e) => {
                                        if (justDraggedRef.current) return;
                                        const g = (e.target as HTMLElement).closest?.('[data-node-idx]');
                                        if (g) {
                                            const idx = Number(g.getAttribute('data-node-idx'));
                                            handleSelectKey(nodes[idx]?.nodeKey ?? null);
                                        } else if (selectedKey) {
                                            handleSelectKey(null);
                                        }
                                    }}
                                >
                                    {!useCanvas && (
                                        <g
                                            transform={`translate(${ATLAS_CX + pan.x} ${ATLAS_CY + pan.y}) scale(${zoom}) translate(${-ATLAS_CX} ${-ATLAS_CY})`}
                                        >
                                            {Array.from({ length: maxDepth }, (_, i) => i + 1).map((d) => (
                                                <circle
                                                    key={`ring-${d}`}
                                                    cx={ATLAS_CX}
                                                    cy={ATLAS_CY}
                                                    r={ringRadiusFor(d)}
                                                    fill={d === 1 ? 'rgba(5,150,105,0.025)' : 'none'}
                                                    stroke={d === 1 ? '#cfe3db' : '#dfdcd2'}
                                                    strokeWidth={d === 1 ? 1.25 : 1}
                                                    strokeDasharray={d === 1 ? undefined : '4 5'}
                                                    opacity={hasPath ? 0.55 : 1}
                                                />
                                            ))}

                                            {visibleEdges.map((e, i) => {
                                                if (highlightSets.pathEdgeKeys.has(edgeKey(e.fromIdx, e.toIdx))) return null;
                                                const a = nodes[e.fromIdx];
                                                const b = nodes[e.toIdx];
                                                if (!a || !b) return null;
                                                const baseOp = showAllEdges ? 0.25 : 0.45;
                                                return (
                                                    <line
                                                        key={`e-${i}`}
                                                        x1={a.x}
                                                        y1={a.y}
                                                        x2={b.x}
                                                        y2={b.y}
                                                        stroke={
                                                            a.distance === 0 || b.distance === 0
                                                                ? TRUST_LEVEL_COLORS[e.level] ?? '#94a3b8'
                                                                : '#94a3b8'
                                                        }
                                                        strokeWidth={e.isTree ? 1.15 : 0.85}
                                                        opacity={hasPath ? Math.min(ATLAS_DIM_OPACITY * 0.7, baseOp) : baseOp}
                                                    />
                                                );
                                            })}

                                            {highlightSets.mutualEdges.map((me, i) => {
                                                const a = nodes[me.from];
                                                const b = nodes[me.to];
                                                if (!a || !b) return null;
                                                return (
                                                    <line
                                                        key={`m-${i}`}
                                                        x1={a.x}
                                                        y1={a.y}
                                                        x2={b.x}
                                                        y2={b.y}
                                                        stroke={MUTUAL_BRIDGE_COLOR}
                                                        strokeWidth={2.1}
                                                        strokeDasharray="5 4"
                                                        strokeLinecap="round"
                                                    />
                                                );
                                            })}

                                            {visibleEdges.map((e, i) => {
                                                if (!highlightSets.pathEdgeKeys.has(edgeKey(e.fromIdx, e.toIdx))) return null;
                                                const a = nodes[e.fromIdx];
                                                const b = nodes[e.toIdx];
                                                if (!a || !b) return null;
                                                return (
                                                    <g key={`p-${i}`}>
                                                        <line
                                                            x1={a.x}
                                                            y1={a.y}
                                                            x2={b.x}
                                                            y2={b.y}
                                                            stroke="rgba(16,185,129,0.28)"
                                                            strokeWidth={9}
                                                            strokeLinecap="round"
                                                        />
                                                        <line
                                                            x1={a.x}
                                                            y1={a.y}
                                                            x2={b.x}
                                                            y2={b.y}
                                                            stroke={PRIMARY_PATH_COLOR}
                                                            strokeWidth={3}
                                                            strokeLinecap="round"
                                                        />
                                                    </g>
                                                );
                                            })}

                                            {nodes.map((n) => {
                                                const onPath = highlightSets.pathNodeIdx.has(n.idx);
                                                const isMutual = highlightSets.mutualNodeIdx.has(n.idx);
                                                const isTarget = n.idx === targetIdx;
                                                const dimmed = hasPath && !onPath && !isMutual && n.distance !== 0;
                                                const r = nodeRadiusFor(n.distance, nodes.length);
                                                const label = displayLabel(n, selfLabel);
                                                const dx = Math.cos(n.angle);
                                                const dy = Math.sin(n.angle);

                                                return (
                                                    <g
                                                        key={n.nodeKey}
                                                        data-node-idx={n.idx}
                                                        opacity={dimmed ? ATLAS_DIM_OPACITY : 1}
                                                        className="cursor-pointer"
                                                    >
                                                        {n.distance === 0 ? (
                                                            <>
                                                                <circle cx={n.x} cy={n.y} r={r + 5} fill="rgba(5,150,105,0.14)" />
                                                                <circle
                                                                    cx={n.x}
                                                                    cy={n.y}
                                                                    r={r}
                                                                    fill="#1e293b"
                                                                    stroke="#059669"
                                                                    strokeWidth={3}
                                                                />
                                                                <text
                                                                    x={n.x}
                                                                    y={n.y + 4}
                                                                    textAnchor="middle"
                                                                    fontSize={12}
                                                                    fontWeight={700}
                                                                    fill="#ffffff"
                                                                >
                                                                    {selfLabel}
                                                                </text>
                                                            </>
                                                        ) : (
                                                            <>
                                                                {isTarget && (
                                                                    <circle cx={n.x} cy={n.y} r={r + 7} fill="rgba(16,185,129,0.22)" />
                                                                )}
                                                                {isMutual && (
                                                                    <circle cx={n.x} cy={n.y} r={r + 5} fill="rgba(124,58,237,0.18)" />
                                                                )}
                                                                <circle
                                                                    cx={n.x}
                                                                    cy={n.y}
                                                                    r={onPath || isMutual ? Math.max(r + 1.5, 6) : r}
                                                                    fill={nodeColorFor(n.distance, n.trustLevel)}
                                                                    stroke={
                                                                        isTarget
                                                                            ? PRIMARY_PATH_COLOR
                                                                            : isMutual
                                                                              ? MUTUAL_BRIDGE_COLOR
                                                                              : '#ffffff'
                                                                    }
                                                                    strokeWidth={isTarget ? 2.8 : onPath || isMutual ? 2.2 : 1.4}
                                                                />
                                                                {(n.distance === 1 || onPath || isMutual || nodes.length <= 24) && (
                                                                    <text
                                                                        x={n.x + dx * (r + 12)}
                                                                        y={n.y + dy * (r + 12) + 4}
                                                                        textAnchor={
                                                                            Math.abs(dx) < 0.28 ? 'middle' : dx > 0 ? 'start' : 'end'
                                                                        }
                                                                        fontSize={n.distance === 1 ? 11.5 : 9.5}
                                                                        fontWeight={n.distance === 1 ? 600 : 500}
                                                                        fill="#1e293b"
                                                                        className="pointer-events-none"
                                                                    >
                                                                        {label}
                                                                    </text>
                                                                )}
                                                            </>
                                                        )}
                                                    </g>
                                                );
                                            })}
                                        </g>
                                    )}
                                </svg>

                                <canvas
                                    ref={canvasRef}
                                    data-testid="atlas-canvas"
                                    style={{ display: useCanvas ? 'block' : 'none' }}
                                    className="absolute inset-0 w-full h-full"
                                    onClick={(e) => {
                                        if (justDraggedRef.current) return;
                                        const hit = hitTestCanvas(e.clientX, e.clientY);
                                        handleSelectKey(hit?.nodeKey ?? null);
                                    }}
                                />

                                {graph.truncated && (
                                    <div className="absolute top-3 left-3 px-3 py-1 rounded-full bg-amber-50/95 border border-amber-200 text-amber-900 text-xs font-medium pointer-events-none">
                                        {t('wotAtlas.truncatedNotice', {
                                            shown: graph.nodes.length - 1,
                                            total: graph.totalInDepth,
                                            defaultValue: `Ausschnitt: ${graph.nodes.length - 1} von ${graph.totalInDepth} in dieser Ebene`,
                                        })}
                                    </div>
                                )}

                                {/* Compact floating selection pill (sidebar stays closed until Details is clicked) */}
                                {details && !drawerOpen && (
                                    <div
                                        data-testid="atlas-selection-pill"
                                        className="absolute bottom-14 left-1/2 -translate-x-1/2 flex items-center gap-2 pl-3 pr-2 py-1.5 rounded-full bg-white/95 border border-emerald-200 shadow-lg text-xs text-theme-primary z-10 whitespace-nowrap"
                                    >
                                        <span
                                            className="w-2.5 h-2.5 rounded-full shrink-0"
                                            style={{ backgroundColor: nodeColorFor(details.distance, details.trustLevel) }}
                                        />
                                        <strong>{displayLabel(details, selfLabel)}</strong>
                                        <span className="text-theme-light">
                                            · {t('wotAtlas.stepsCount', {
                                                count: details.distance,
                                                defaultValue: `${details.distance} Schritt(e)`,
                                            })}
                                            {mutualCount > 0 &&
                                                ` · ${t('wotAtlas.mutualShort', {
                                                    count: mutualCount,
                                                    defaultValue: `${mutualCount} gemeinsame`,
                                                })}`}
                                        </span>
                                        <button
                                            type="button"
                                            data-testid="atlas-open-details-btn"
                                            onClick={() => setDrawerOpen(true)}
                                            className="inline-flex items-center gap-0.5 px-2.5 py-1 rounded-full bg-emerald-50 text-emerald-800 font-semibold hover:bg-emerald-100 cursor-pointer"
                                        >
                                            <span>{t('wotAtlas.detailsBtn', 'Details')}</span>
                                            <ChevronRight size={13} />
                                        </button>
                                        <button
                                            type="button"
                                            onClick={() => handleSelectKey(null)}
                                            aria-label={t('common.close', 'Schließen')}
                                            className="p-1 rounded-full text-theme-light hover:bg-stone-100 cursor-pointer"
                                        >
                                            <X size={13} />
                                        </button>
                                    </div>
                                )}

                                {/* Legend */}
                                <div className="hidden sm:flex absolute bottom-3 left-3 items-center gap-3 px-3 py-1 rounded-full bg-white/90 border border-theme-subtle text-[11px] text-theme-secondary pointer-events-none">
                                    <span className="inline-flex items-center gap-1">
                                        <span className="w-2 h-2 rounded-full bg-emerald-600" />
                                        {t('contacts.trustLevelClose', 'Eng vertraut')}
                                    </span>
                                    <span className="inline-flex items-center gap-1">
                                        <span className="w-2 h-2 rounded-full bg-blue-600" />
                                        {t('contacts.trustLevelFriend', 'Freund')}
                                    </span>
                                    <span className="inline-flex items-center gap-1">
                                        <span className="w-2 h-2 rounded-full bg-amber-600" />
                                        {t('contacts.trustLevelAcquaintance', 'Bekannt')}
                                    </span>
                                    <span className="inline-flex items-center gap-1">
                                        <span className="w-2 h-2 rounded-full bg-slate-500" />
                                        {t('wotAtlas.ring23Legend', 'Ebene 2–3')}
                                    </span>
                                </div>

                                {/* Zoom controls */}
                                <div className="absolute bottom-3 right-3 inline-flex items-center gap-0.5 p-1 rounded-full bg-white/90 border border-theme-subtle shadow-xs">
                                    <button
                                        type="button"
                                        onClick={() => setZoom((z) => Math.max(0.55, z * 0.8))}
                                        className="w-7 h-7 rounded-full grid place-items-center text-theme-secondary hover:bg-stone-100 cursor-pointer"
                                        aria-label={t('profile.geo.zoomOut', 'Herauszoomen')}
                                    >
                                        <Minus size={14} />
                                    </button>
                                    <button
                                        type="button"
                                        onClick={() => setZoom((z) => Math.min(4.2, z * 1.25))}
                                        className="w-7 h-7 rounded-full grid place-items-center text-theme-secondary hover:bg-stone-100 cursor-pointer"
                                        aria-label={t('profile.geo.zoomIn', 'Hineinzoomen')}
                                    >
                                        <Plus size={14} />
                                    </button>
                                    <button
                                        type="button"
                                        onClick={() => {
                                            setZoom(1);
                                            setPan({ x: 0, y: 0 });
                                        }}
                                        className="w-7 h-7 rounded-full grid place-items-center text-theme-secondary hover:bg-stone-100 cursor-pointer"
                                        aria-label={t('profile.geo.zoomReset', 'Ansicht zurücksetzen')}
                                    >
                                        <RotateCcw size={13} />
                                    </button>
                                </div>
                            </>
                        )}
                    </div>

                    {/* Opt-in detail sidebar */}
                    {drawerOpen && details && (
                        <aside
                            data-testid="atlas-detail-drawer"
                            className="border-t lg:border-t-0 lg:border-l border-theme-subtle bg-white flex flex-col max-h-[420px] lg:max-h-none overflow-y-auto"
                        >
                            <div className="flex items-start justify-between gap-2 p-4 border-b border-theme-subtle">
                                <div className="flex items-center gap-3 min-w-0">
                                    <span
                                        className="w-10 h-10 rounded-full text-white font-bold text-sm flex items-center justify-center shrink-0"
                                        style={{ backgroundColor: nodeColorFor(details.distance, details.trustLevel) }}
                                    >
                                        {details.isKnownContact && details.displayName
                                            ? details.displayName.charAt(0).toUpperCase()
                                            : details.shortId}
                                    </span>
                                    <div className="min-w-0">
                                        <h2 className="text-sm font-bold text-theme-primary truncate">
                                            {displayLabel(details, selfLabel)}
                                        </h2>
                                        <p className="text-xs text-theme-light">
                                            {details.distance === 1
                                                ? trustLabel(details.trustLevel)
                                                : t('wotAtlas.ringLabel', {
                                                      depth: details.distance,
                                                      defaultValue: `Ebene ${details.distance}`,
                                                  })}
                                        </p>
                                    </div>
                                </div>
                                <button
                                    type="button"
                                    aria-label={t('common.close', 'Schließen')}
                                    onClick={() => setDrawerOpen(false)}
                                    className="p-1.5 rounded-full text-theme-light hover:bg-stone-100 cursor-pointer"
                                >
                                    <X size={16} />
                                </button>
                            </div>

                            <div className="p-4 border-b border-theme-subtle space-y-2.5">
                                <h3 className="text-[11px] font-black uppercase tracking-wider text-theme-light">
                                    {t('wotAtlas.pathTitle', 'Verbindung zu dir')}
                                </h3>
                                <div className="space-y-2">
                                    <div className="flex items-center gap-2.5 text-xs">
                                        <span className="w-2.5 h-2.5 rounded-full bg-slate-800 shrink-0" />
                                        <span className="font-semibold text-theme-primary">{selfLabel}</span>
                                    </div>
                                    {details.path.map((step) => (
                                        <div key={step.nodeKey} className="flex items-start gap-2.5 text-xs pl-1 border-l-2 border-emerald-200 ml-1">
                                            <span
                                                className="w-2.5 h-2.5 rounded-full mt-0.5 shrink-0"
                                                style={{ backgroundColor: nodeColorFor(step.distance, step.edgeLevel) }}
                                            />
                                            <div>
                                                <div className="font-semibold text-theme-primary">
                                                    {displayLabel(step, selfLabel)}
                                                </div>
                                                <div className="text-[11px] text-emerald-700">
                                                    {trustLabel(step.edgeLevel)}
                                                </div>
                                            </div>
                                        </div>
                                    ))}
                                </div>
                            </div>

                            <div className="p-4 space-y-2.5">
                                <h3 className="text-[11px] font-black uppercase tracking-wider text-theme-light">
                                    {t('wotAtlas.mutualTitle', {
                                        count: mutualCount,
                                        defaultValue: `Gemeinsame Kontakte (${mutualCount})`,
                                    })}
                                </h3>
                                {details.distance >= 3 ? (
                                    <p className="text-xs text-theme-light bg-stone-50 rounded-xl p-3">
                                        {t(
                                            'wotAtlas.mutualRing3Empty',
                                            'Auf Ebene 3 gibt es keine gemeinsamen direkten Kontakte — die Verbindung läuft über Ebene 2.',
                                        )}
                                    </p>
                                ) : details.mutualContacts.length === 0 ? (
                                    <p className="text-xs text-theme-light bg-stone-50 rounded-xl p-3">
                                        {t(
                                            'wotAtlas.mutualNone',
                                            'Derzeit sind keine weiteren deiner direkten Kontakte verbunden.',
                                        )}
                                    </p>
                                ) : (
                                    <div className="space-y-1">
                                        {details.mutualContacts.map((m) => (
                                            <button
                                                key={m.nodeKey}
                                                type="button"
                                                onClick={() => handleSelectKey(m.nodeKey)}
                                                className="w-full flex items-center justify-between gap-2 px-2.5 py-2 rounded-xl hover:bg-stone-50 text-left cursor-pointer"
                                            >
                                                <span className="flex items-center gap-2.5 min-w-0">
                                                    <span
                                                        className="w-7 h-7 rounded-full text-white text-xs font-bold flex items-center justify-center shrink-0"
                                                        style={{
                                                            backgroundColor:
                                                                TRUST_LEVEL_COLORS[m.ownLevel] ?? TRUST_LEVEL_COLORS[1],
                                                        }}
                                                    >
                                                        {m.displayName.charAt(0).toUpperCase()}
                                                    </span>
                                                    <span className="min-w-0">
                                                        <span className="block text-xs font-semibold text-theme-primary truncate">
                                                            {m.displayName}
                                                        </span>
                                                        <span className="block text-[11px] text-theme-light">
                                                            {m.onShortestPath
                                                                ? t('wotAtlas.onShortestPath', 'Teil des kürzesten Pfads')
                                                                : trustLabel(m.ownLevel)}
                                                        </span>
                                                    </span>
                                                </span>
                                                <ChevronRight size={14} className="text-theme-light shrink-0" />
                                            </button>
                                        ))}
                                    </div>
                                )}
                            </div>
                        </aside>
                    )}
                </div>
            </div>
        </PageLayout>
    );
};

export default NetworkAtlasView;
