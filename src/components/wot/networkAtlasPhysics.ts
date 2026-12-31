// src/components/wot/networkAtlasPhysics.ts
// Pure, I/O-free ring-tethered layout and physics engine for the Network Atlas.
// Hard invariant: settling MUST stop automatically within PHYSICS_MAX_DURATION_MS (2 s) to save CPU & battery.

import type { WotNetworkEdgeDto, WotNetworkNodeDto } from '../../types';

export const ATLAS_VIEW_W = 860;
export const ATLAS_VIEW_H = 600;
export const ATLAS_CX = ATLAS_VIEW_W / 2;
export const ATLAS_CY = ATLAS_VIEW_H / 2;
export const AUTO_CANVAS_NODE_THRESHOLD = 250;
export const PHYSICS_MAX_DURATION_MS = 2000;
export const PHYSICS_MAX_STEPS = 120;
export const PHYSICS_MIN_ALPHA = 0.025;
export const ATLAS_DIM_OPACITY = 0.12;
export const ATLAS_MIN_ZOOM = 0.55;
export const ATLAS_MAX_ZOOM = 4.2;

export const TRUST_LEVEL_COLORS: Readonly<Record<number, string>> = {
    3: '#059669', // Eng vertraut (emerald)
    2: '#2563eb', // Freund (royal blue)
    1: '#d97706', // Bekannt (amber)
};

export const RING_COLORS: Readonly<Record<number, string>> = {
    0: '#1e293b',
    2: '#64748b',
    3: '#94a3b8',
};

export const PRIMARY_PATH_COLOR = '#047857';
export const MUTUAL_BRIDGE_COLOR = '#7c3aed';

export function ringRadiusFor(distance: number): number {
    if (distance <= 0) return 0;
    if (distance === 1) return 92;
    if (distance === 2) return 202;
    return 286;
}

/**
 * Square world span tailored to the currently visible ring depth so portrait
 * mobile viewports fill the screen instead of reserving empty space for ring 3.
 */
export function atlasFitSize(maxDepth: number): number {
    const clampedDepth = Math.max(1, Math.min(3, Math.round(maxDepth)));
    const outerR = ringRadiusFor(clampedDepth);
    const pad = clampedDepth === 1 ? 68 : clampedDepth === 2 ? 52 : 44;
    return Math.round(2 * (outerR + pad));
}

export function computeAtlasViewportTransform(
    width: number,
    height: number,
    fitSize: number,
): { fitScale: number; offsetX: number; offsetY: number } {
    const safeW = Math.max(1, width);
    const safeH = Math.max(1, height);
    const safeFit = Math.max(1, fitSize);
    const fitScale = Math.min(safeW / safeFit, safeH / safeFit);
    return {
        fitScale,
        offsetX: (safeW - safeFit * fitScale) / 2,
        offsetY: (safeH - safeFit * fitScale) / 2,
    };
}

export function computePinchTransform(params: {
    startZoom: number;
    startPan: { x: number; y: number };
    startDist: number;
    startMid: { x: number; y: number };
    currDist: number;
    currMid: { x: number; y: number };
    viewportCenter: { x: number; y: number };
    fitScale: number;
}): { zoom: number; pan: { x: number; y: number } } {
    const {
        startZoom,
        startPan,
        startDist,
        startMid,
        currDist,
        currMid,
        viewportCenter,
        fitScale,
    } = params;
    if (startDist < 8 || currDist < 1 || fitScale <= 0 || startZoom <= 0) {
        return { zoom: startZoom, pan: startPan };
    }
    const nextZoom = Math.max(
        ATLAS_MIN_ZOOM,
        Math.min(ATLAS_MAX_ZOOM, startZoom * (currDist / startDist)),
    );
    const startRelX = (startMid.x - viewportCenter.x) / fitScale;
    const startRelY = (startMid.y - viewportCenter.y) / fitScale;
    const currRelX = (currMid.x - viewportCenter.x) / fitScale;
    const currRelY = (currMid.y - viewportCenter.y) / fitScale;
    const worldAtStartX = (startRelX - startPan.x) / startZoom;
    const worldAtStartY = (startRelY - startPan.y) / startZoom;
    return {
        zoom: nextZoom,
        pan: {
            x: currRelX - worldAtStartX * nextZoom,
            y: currRelY - worldAtStartY * nextZoom,
        },
    };
}

export function nodeColorFor(distance: number, trustLevel: number): string {
    if (distance === 0) return RING_COLORS[0];
    if (distance === 1) return TRUST_LEVEL_COLORS[trustLevel] ?? TRUST_LEVEL_COLORS[1];
    return RING_COLORS[distance] ?? RING_COLORS[3];
}

export interface PositionedAtlasNode extends WotNetworkNodeDto {
    idx: number;
    x: number;
    y: number;
    vx: number;
    vy: number;
    angle: number;
    radius: number;
}

function hashSeed(input: string): number {
    let h = 2166136261 >>> 0;
    for (let i = 0; i < input.length; i++) {
        h ^= input.charCodeAt(i);
        h = Math.imul(h, 16777619);
    }
    return h >>> 0;
}

function mulberry32(seed: number): () => number {
    let a = seed >>> 0;
    return () => {
        a |= 0;
        a = (a + 0x6d2b79f5) | 0;
        let t = Math.imul(a ^ (a >>> 15), 1 | a);
        t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
}

/**
 * Deterministic initial concentric ring placement grouped loosely near each node's tree parent.
 */
export function buildInitialAtlasPositions(
    nodes: WotNetworkNodeDto[],
    edges: WotNetworkEdgeDto[],
): PositionedAtlasNode[] {
    const parentOf = new Map<number, number>();
    for (const e of edges) {
        if (e.isTree && !parentOf.has(e.toIdx)) {
            parentOf.set(e.toIdx, e.fromIdx);
        }
    }

    const byRing = new Map<number, number[]>();
    nodes.forEach((n, idx) => {
        const list = byRing.get(n.distance) ?? [];
        list.push(idx);
        byRing.set(n.distance, list);
    });

    const positioned: PositionedAtlasNode[] = nodes.map((n, idx) => ({
        ...n,
        idx,
        x: ATLAS_CX,
        y: ATLAS_CY,
        vx: 0,
        vy: 0,
        angle: 0,
        radius: 0,
    }));

    const r1 = byRing.get(1) ?? [];
    r1.forEach((idx, pos) => {
        const node = positioned[idx];
        const angle = -Math.PI / 2 + Math.PI / Math.max(1, r1.length) + (2 * Math.PI * pos) / Math.max(1, r1.length);
        const radius = ringRadiusFor(1);
        node.angle = angle;
        node.radius = radius;
        node.x = ATLAS_CX + Math.cos(angle) * radius;
        node.y = ATLAS_CY + Math.sin(angle) * radius;
    });

    const maxDist = Math.max(0, ...Array.from(byRing.keys()));
    for (let d = 2; d <= maxDist; d++) {
        const list = byRing.get(d) ?? [];
        const baseR = ringRadiusFor(d);
        const groups = new Map<number, number[]>();
        for (const idx of list) {
            const pIdx = parentOf.get(idx) ?? 0;
            const g = groups.get(pIdx) ?? [];
            g.push(idx);
            groups.set(pIdx, g);
        }
        groups.forEach((children, pIdx) => {
            const pAngle = positioned[pIdx]?.angle ?? -Math.PI / 2;
            const spread = Math.min(0.85, Math.max(0.14, Math.sqrt(children.length) * 0.14));
            children.forEach((cIdx, pos) => {
                const node = positioned[cIdx];
                const rng = mulberry32(hashSeed(node.nodeKey));
                const slot = children.length === 1 ? 0 : -0.5 + pos / (children.length - 1);
                const angle = pAngle + slot * spread + (rng() - 0.5) * 0.08;
                const radius = baseR + (rng() - 0.5) * (d === 2 ? 24 : 32);
                node.angle = angle;
                node.radius = radius;
                node.x = ATLAS_CX + Math.cos(angle) * radius;
                node.y = ATLAS_CY + Math.sin(angle) * radius;
            });
        });
    }

    return positioned;
}

/**
 * Advances the ring-tethered force simulation by one damped step using a spatial hash grid.
 * Node 0 (self) and any currently dragged node stay strictly pinned.
 */
export function stepAtlasPhysics(
    nodes: PositionedAtlasNode[],
    edges: WotNetworkEdgeDto[],
    alpha: number,
    draggedIdx: number | null = null,
): void {
    const count = nodes.length;
    if (count <= 1) return;

    const minDist = count > 400 ? 15 : count > 120 ? 22 : 34;
    const cellSize = Math.max(24, minDist * 1.45);
    const grid = new Map<string, PositionedAtlasNode[]>();

    for (let i = 0; i < count; i++) {
        const n = nodes[i];
        const key = `${Math.floor(n.x / cellSize)},${Math.floor(n.y / cellSize)}`;
        const bucket = grid.get(key);
        if (bucket) bucket.push(n);
        else grid.set(key, [n]);
    }

    const repulseStrength = count > 400 ? 1.15 : 0.72;
    for (let i = 0; i < count; i++) {
        const a = nodes[i];
        if (a.distance === 0) continue;
        const gx = Math.floor(a.x / cellSize);
        const gy = Math.floor(a.y / cellSize);

        for (let ox = -1; ox <= 1; ox++) {
            for (let oy = -1; oy <= 1; oy++) {
                const bucket = grid.get(`${gx + ox},${gy + oy}`);
                if (!bucket) continue;
                for (let k = 0; k < bucket.length; k++) {
                    const b = bucket[k];
                    if (b.idx === a.idx) continue;
                    let dx = a.x - b.x;
                    let dy = a.y - b.y;
                    let d = Math.hypot(dx, dy);
                    const targetGap = a.distance === b.distance ? minDist : minDist * 0.85;
                    if (d < targetGap) {
                        if (d < 0.01) {
                            dx = Math.cos(a.angle + 0.17);
                            dy = Math.sin(a.angle + 0.17);
                            d = 1;
                        }
                        const f = ((targetGap - d) / targetGap) * repulseStrength * alpha * 2.2;
                        a.vx += (dx / d) * f;
                        a.vy += (dy / d) * f;
                    }
                }
            }
        }
    }

    for (let i = 0; i < edges.length; i++) {
        const e = edges[i];
        const a = nodes[e.fromIdx];
        const b = nodes[e.toIdx];
        if (!a || !b) continue;
        const dx = b.x - a.x;
        const dy = b.y - a.y;
        const d = Math.hypot(dx, dy) || 0.01;
        const sameRing = a.distance === b.distance;
        const idealLen = sameRing
            ? (count > 400 ? 46 : 62)
            : Math.max(52, Math.abs(ringRadiusFor(b.distance) - ringRadiusFor(a.distance)) * 1.04);
        const stiffness = count > 400
            ? (e.isTree ? 0.014 : (sameRing ? 0.004 : 0.002))
            : (e.isTree ? 0.024 : (sameRing ? 0.011 : 0.005));
        const f = Math.max(-24, Math.min(24, d - idealLen)) * stiffness * alpha;
        const fx = (dx / d) * f;
        const fy = (dy / d) * f;
        if (a.distance !== 0) {
            a.vx += fx;
            a.vy += fy;
        }
        if (b.distance !== 0) {
            b.vx -= fx;
            b.vy -= fy;
        }
    }

    for (let i = 0; i < count; i++) {
        const n = nodes[i];
        if (n.distance === 0 || n.idx === draggedIdx) {
            if (n.distance === 0) {
                n.x = ATLAS_CX;
                n.y = ATLAS_CY;
            }
            n.vx = 0;
            n.vy = 0;
            continue;
        }

        const rx = n.x - ATLAS_CX;
        const ry = n.y - ATLAS_CY;
        const dist = Math.hypot(rx, ry) || 1;
        const targetR = ringRadiusFor(n.distance);
        const pull = (targetR - dist) * (n.distance === 1 ? 0.18 : 0.11) * alpha;
        n.vx = (n.vx + (rx / dist) * pull) * 0.78;
        n.vy = (n.vy + (ry / dist) * pull) * 0.78;

        const speed = Math.hypot(n.vx, n.vy);
        if (speed > 8.5) {
            n.vx = (n.vx / speed) * 8.5;
            n.vy = (n.vy / speed) * 8.5;
        }

        n.x += n.vx;
        n.y += n.vy;

        const nx = n.x - ATLAS_CX;
        const ny = n.y - ATLAS_CY;
        const nd = Math.hypot(nx, ny) || 1;
        const bandHalf = n.distance === 1 ? 10 : n.distance === 2 ? 25 : 28;
        const clamped = Math.max(targetR - bandHalf, Math.min(targetR + bandHalf, nd));
        n.x = ATLAS_CX + (nx / nd) * clamped;
        n.y = ATLAS_CY + (ny / nd) * clamped;
        n.angle = Math.atan2(n.y - ATLAS_CY, n.x - ATLAS_CX);
        n.radius = clamped;
    }
}

/**
 * Hard stop predicate guaranteeing rendering halts <= PHYSICS_MAX_DURATION_MS after motion starts.
 */
export function shouldStopPhysics(
    elapsedMs: number,
    step: number,
    alpha: number,
    isDraggingNode: boolean,
): boolean {
    if (isDraggingNode) return false;
    return (
        elapsedMs >= PHYSICS_MAX_DURATION_MS ||
        step >= PHYSICS_MAX_STEPS ||
        alpha <= PHYSICS_MIN_ALPHA
    );
}

export type AtlasLabelAnchor = 'start' | 'end' | 'middle';

export interface AtlasLabelInput {
    idx: number;
    x: number;
    y: number;
    r: number;
    angle: number;
    distance: number;
    rawLabel: string;
    fontSize: number;
    isPriority: boolean;
    isCardOnly?: boolean;
}

export interface AtlasLabelObstacle {
    idx: number;
    x: number;
    y: number;
    r: number;
}

export interface PositionedAtlasLabel {
    idx: number;
    x: number;
    y: number;
    text: string;
    textAnchor: AtlasLabelAnchor;
    fontSize: number;
    isPriority: boolean;
    isCardOnly?: boolean;
}

interface LabelBox {
    left: number;
    right: number;
    top: number;
    bottom: number;
}

function truncateCodePoints(text: string, maxChars: number): string {
    const chars = Array.from(text);
    if (chars.length <= maxChars) return text;
    return `${chars.slice(0, maxChars - 1).join('').trimEnd()}…`;
}

function abbreviateFirstAndInitial(label: string, maxAbbrevChars = 13, maxSingleChars = 11): string {
    const parts = label.split(/\s+/);
    if (parts.length >= 2) {
        const initial = Array.from(parts[1])[0] ?? '';
        const abbreviated = `${parts[0]} ${initial}.`;
        if (Array.from(abbreviated).length <= maxAbbrevChars) return abbreviated;
    }
    return truncateCodePoints(label, maxSingleChars);
}

/**
 * Calm 3-tier semantic label formatting:
 * - Active, path, mutual, and ring-1-only labels always show the full name.
 * - Passive ring-1 labels gently shorten to "First L." while outer rings are shown at low zoom.
 * - Passive hop-2+ labels step from first word (medium zoom/density) -> "First L." -> full name.
 */
export function formatAtlasLabel(
    rawLabel: string,
    options: { isPriority: boolean; distance: number; zoom: number; maxDepth: number; totalNodes?: number },
): string {
    const label = rawLabel.trim();
    if (!label) return rawLabel;
    if (options.isPriority || options.maxDepth <= 1) {
        return label;
    }

    if (options.distance === 1) {
        if (options.zoom >= 1.55) return label;
        const maxChars = 11;
        if (Array.from(label).length <= maxChars) return label;
        return abbreviateFirstAndInitial(label, 13, maxChars);
    }

    const total = options.totalNodes ?? 0;
    if (options.zoom >= 2.4) return label;
    if (options.zoom >= 1.8 || (total > 0 && total <= 24)) {
        return abbreviateFirstAndInitial(label, 13, 11);
    }
    const firstWord = label.split(/\s+/)[0] ?? label;
    return truncateCodePoints(firstWord, 8);
}

function estimateLabelWidth(text: string, fontSize: number): number {
    return text.length * fontSize * 0.58 + 4;
}

function boxForLabel(x: number, y: number, w: number, h: number, anchor: AtlasLabelAnchor): LabelBox {
    const left = anchor === 'middle' ? x - w / 2 : anchor === 'end' ? x - w : x;
    return {
        left,
        right: left + w,
        top: y - h / 2,
        bottom: y + h / 2,
    };
}

function boxesOverlapArea(a: LabelBox, b: LabelBox): number {
    const ox = Math.min(a.right, b.right) - Math.max(a.left, b.left);
    const oy = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
    return ox > 0 && oy > 0 ? ox * oy : 0;
}

function rectCircleOverlapCost(box: LabelBox, obs: AtlasLabelObstacle, pad: number): number {
    const cx = Math.max(box.left, Math.min(obs.x, box.right));
    const cy = Math.max(box.top, Math.min(obs.y, box.bottom));
    const d = Math.hypot(obs.x - cx, obs.y - cy);
    const threshold = obs.r + pad;
    if (d >= threshold) return 0;
    const pen = threshold - d;
    return pen * pen * 6;
}

/**
 * Places visible node labels with smart candidate selection (avoiding ring-2 dots)
 * followed by bounded, damped label-to-label and label-to-node repulsion.
 * Nodes themselves are never moved; priority labels stay anchored on top.
 */
export function layoutAtlasLabels(
    inputs: AtlasLabelInput[],
    obstacles: AtlasLabelObstacle[],
    options: { maxDepth: number; zoom: number; totalNodes?: number },
): PositionedAtlasLabel[] {
    if (inputs.length === 0) return [];

    interface WorkingLabel {
        input: AtlasLabelInput;
        text: string;
        w: number;
        h: number;
        anchorX: number;
        anchorY: number;
        x: number;
        y: number;
        textAnchor: AtlasLabelAnchor;
    }

    const working: WorkingLabel[] = inputs.map((input) => {
        const text = formatAtlasLabel(input.rawLabel, {
            isPriority: input.isPriority,
            distance: input.distance,
            zoom: options.zoom,
            maxDepth: options.maxDepth,
            totalNodes: options.totalNodes,
        });
        const w = estimateLabelWidth(text, input.fontSize);
        const h = input.fontSize * 1.25;
        const dx = Math.cos(input.angle);
        const dy = Math.sin(input.angle);
        const outDist = input.r + 10;
        const outAnchor: AtlasLabelAnchor = Math.abs(dx) < 0.28 ? 'middle' : dx > 0 ? 'start' : 'end';

        const candidates: Array<{ x: number; y: number; anchor: AtlasLabelAnchor; bias: number }> = [
            // Default outward placement
            { x: input.x + dx * outDist, y: input.y + dy * outDist, anchor: outAnchor, bias: 0 },
        ];

        // Non-priority ring-1 labels can dodge above/below or inward when ring 2 sits right behind them
        if (input.distance === 1 && !input.isPriority && options.maxDepth >= 2) {
            candidates.push(
                { x: input.x, y: input.y - input.r - h * 0.65, anchor: 'middle', bias: 26 },
                { x: input.x, y: input.y + input.r + h * 0.65, anchor: 'middle', bias: 26 },
                {
                    x: input.x - dx * outDist,
                    y: input.y - dy * outDist,
                    anchor: outAnchor === 'middle' ? 'middle' : outAnchor === 'start' ? 'end' : 'start',
                    bias: 48,
                },
            );
        }

        let best = candidates[0];
        let bestCost = Infinity;
        for (const cand of candidates) {
            const box = boxForLabel(cand.x, cand.y, w, h, cand.anchor);
            let cost = cand.bias;
            for (const obs of obstacles) {
                if (obs.idx === input.idx) continue;
                cost += rectCircleOverlapCost(box, obs, 5);
            }
            if (cost < bestCost) {
                bestCost = cost;
                best = cand;
            }
        }

        return {
            input,
            text,
            w,
            h,
            anchorX: best.x,
            anchorY: best.y,
            x: best.x,
            y: best.y,
            textAnchor: best.anchor,
        };
    });

    // Bounded damped repulsion on label boxes only (priority labels stay pinned as anchors)
    const maxDrift = 28;
    for (let iter = 0; iter < 4; iter++) {
        for (let i = 0; i < working.length; i++) {
            const a = working[i];
            const boxA = boxForLabel(a.x, a.y, a.w, a.h, a.textAnchor);
            const centerAX = (boxA.left + boxA.right) / 2;
            const centerAY = (boxA.top + boxA.bottom) / 2;

            for (let j = i + 1; j < working.length; j++) {
                const b = working[j];
                const boxB = boxForLabel(b.x, b.y, b.w, b.h, b.textAnchor);
                if (boxesOverlapArea(boxA, boxB) <= 0) continue;

                const ox = Math.min(boxA.right, boxB.right) - Math.max(boxA.left, boxB.left);
                const oy = Math.min(boxA.bottom, boxB.bottom) - Math.max(boxA.top, boxB.top);
                const centerBX = (boxB.left + boxB.right) / 2;
                const centerBY = (boxB.top + boxB.bottom) / 2;
                const dirY = centerAY === centerBY ? (a.input.idx < b.input.idx ? -1 : 1) : (centerAY < centerBY ? -1 : 1);
                const dirX = centerAX === centerBX ? 0 : (centerAX < centerBX ? -1 : 1);
                const pushY = Math.min(10, oy * 0.55 + 1.5);
                const pushX = ox > 12 ? 0 : Math.min(4, ox * 0.25);

                if (a.input.isPriority && !b.input.isPriority) {
                    b.y -= dirY * pushY * 1.4;
                    b.x -= dirX * pushX;
                } else if (b.input.isPriority && !a.input.isPriority) {
                    a.y += dirY * pushY * 1.4;
                    a.x += dirX * pushX;
                } else if (!a.input.isPriority && !b.input.isPriority) {
                    a.y += dirY * pushY * 0.7;
                    b.y -= dirY * pushY * 0.7;
                    a.x += dirX * pushX * 0.5;
                    b.x -= dirX * pushX * 0.5;
                }
            }

            if (a.input.isPriority) continue;

            // Refresh boxA after pairwise label repulsion so obstacle avoidance uses current position
            const updatedBoxA = boxForLabel(a.x, a.y, a.w, a.h, a.textAnchor);
            const updatedCenterAX = (updatedBoxA.left + updatedBoxA.right) / 2;
            const updatedCenterAY = (updatedBoxA.top + updatedBoxA.bottom) / 2;

            // Gentle push away from nearby obstacle dots (e.g. ring 2 or center self)
            for (const obs of obstacles) {
                if (obs.idx === a.input.idx) continue;
                const closestX = Math.max(updatedBoxA.left, Math.min(obs.x, updatedBoxA.right));
                const closestY = Math.max(updatedBoxA.top, Math.min(obs.y, updatedBoxA.bottom));
                const dx = updatedCenterAX - obs.x;
                const dy = updatedCenterAY - obs.y;
                const d = Math.hypot(obs.x - closestX, obs.y - closestY);
                const pad = obs.r + 4;
                if (d < pad) {
                    const len = Math.hypot(dx, dy) || 1;
                    const push = Math.min(6, (pad - d) * 0.65);
                    a.x += (dx / len) * push;
                    a.y += (dy / len) * push;
                }
            }

            const driftX = a.x - a.anchorX;
            const driftY = a.y - a.anchorY;
            const drift = Math.hypot(driftX, driftY);
            if (drift > maxDrift) {
                a.x = a.anchorX + (driftX / drift) * maxDrift;
                a.y = a.anchorY + (driftY / drift) * maxDrift;
            }
        }

        // Clamp every non-priority label (including ones pushed as `b`) after each iteration
        for (let i = 0; i < working.length; i++) {
            const item = working[i];
            if (item.input.isPriority) continue;
            const dx = item.x - item.anchorX;
            const dy = item.y - item.anchorY;
            const d = Math.hypot(dx, dy);
            if (d > maxDrift) {
                item.x = item.anchorX + (dx / d) * maxDrift;
                item.y = item.anchorY + (dy / d) * maxDrift;
            }
        }
    }

    // Draw priority labels last so they always sit cleanly on top.
    // Passive hop-2+ labels are skipped if they still collide with another kept label or dot.
    working.sort((a, b) => {
        const rankA = a.input.isPriority ? 2 : a.input.distance === 1 ? 1 : 0;
        const rankB = b.input.isPriority ? 2 : b.input.distance === 1 ? 1 : 0;
        return rankB - rankA || a.input.idx - b.input.idx;
    });

    const kept: WorkingLabel[] = [];
    const keptBoxes: LabelBox[] = [];
    for (const item of working) {
        const isPassiveOuter = !item.input.isPriority && item.input.distance >= 2;
        const box = boxForLabel(item.x, item.y, item.w, item.h, item.textAnchor);
        if (isPassiveOuter) {
            const hitsLabel = keptBoxes.some((other) => boxesOverlapArea(box, other) > 0);
            const hitsDot = obstacles.some(
                (obs) => obs.idx !== item.input.idx && rectCircleOverlapCost(box, obs, 2) > 0,
            );
            if (hitsLabel || hitsDot) continue;
        }
        kept.push(item);
        keptBoxes.push(box);
    }

    // Reverse back so priority labels render last (on top)
    kept.reverse();

    return kept.map((item) => ({
        idx: item.input.idx,
        x: item.x,
        y: item.y,
        text: item.text,
        textAnchor: item.textAnchor,
        fontSize: item.input.fontSize,
        isPriority: item.input.isPriority,
        isCardOnly: item.input.isCardOnly,
    }));
}
