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
    if (distance === 1) return 96;
    if (distance === 2) return 182;
    return 262;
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
