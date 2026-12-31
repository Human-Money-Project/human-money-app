import { describe, it, expect } from 'vitest';
import {
    ATLAS_CX,
    ATLAS_CY,
    ATLAS_MAX_ZOOM,
    ATLAS_MIN_ZOOM,
    PHYSICS_MAX_DURATION_MS,
    PHYSICS_MAX_STEPS,
    PHYSICS_MIN_ALPHA,
    TRUST_LEVEL_COLORS,
    atlasFitSize,
    buildInitialAtlasPositions,
    computeAtlasViewportTransform,
    computePinchTransform,
    formatAtlasLabel,
    layoutAtlasLabels,
    ringRadiusFor,
    shouldStopPhysics,
    stepAtlasPhysics,
} from '../networkAtlasPhysics';

describe('networkAtlasPhysics', () => {
    it('uses three unmistakably distinct trust tier colors', () => {
        expect(TRUST_LEVEL_COLORS[3]).toBe('#059669');
        expect(TRUST_LEVEL_COLORS[2]).toBe('#2563eb');
        expect(TRUST_LEVEL_COLORS[1]).toBe('#d97706');
        expect(new Set(Object.values(TRUST_LEVEL_COLORS)).size).toBe(3);
    });

    it('keeps self pinned at center and prevents NaN coordinates while settling', () => {
        const nodes = [
            { nodeKey: 'self', shortId: 'self', isKnownContact: true, distance: 0, trustLevel: 3 },
            { nodeKey: 'a', shortId: '…0001', displayName: 'Alice', isKnownContact: true, distance: 1, trustLevel: 3 },
            { nodeKey: 'b', shortId: '…0002', displayName: 'Bob', isKnownContact: true, distance: 1, trustLevel: 2 },
            { nodeKey: 'c', shortId: '…0003', isKnownContact: false, distance: 2, trustLevel: 1 },
        ];
        const edges = [
            { fromIdx: 0, toIdx: 1, level: 3, isTree: true },
            { fromIdx: 0, toIdx: 2, level: 2, isTree: true },
            { fromIdx: 1, toIdx: 3, level: 1, isTree: true },
            { fromIdx: 2, toIdx: 3, level: 1, isTree: false },
        ];

        const pos = buildInitialAtlasPositions(nodes, edges);
        let alpha = 1;
        for (let step = 0; step < 60; step++) {
            stepAtlasPhysics(pos, edges, alpha);
            alpha *= 0.96;
        }

        expect(pos[0].x).toBe(ATLAS_CX);
        expect(pos[0].y).toBe(ATLAS_CY);
        for (const n of pos) {
            expect(Number.isNaN(n.x)).toBe(false);
            expect(Number.isNaN(n.y)).toBe(false);
            expect(Math.hypot(n.x - ATLAS_CX, n.y - ATLAS_CY)).toBeLessThanOrEqual(292);
        }
    });

    it('stops physics automatically at 2000ms, max steps, or low alpha unless dragging', () => {
        expect(shouldStopPhysics(0, 0, 1, false)).toBe(false);
        expect(shouldStopPhysics(PHYSICS_MAX_DURATION_MS, 5, 0.9, false)).toBe(true);
        expect(shouldStopPhysics(100, PHYSICS_MAX_STEPS, 0.9, false)).toBe(true);
        expect(shouldStopPhysics(100, 10, PHYSICS_MIN_ALPHA, false)).toBe(true);
        // While user actively drags a node, simulation stays responsive
        expect(shouldStopPhysics(PHYSICS_MAX_DURATION_MS + 500, PHYSICS_MAX_STEPS, 0.01, true)).toBe(false);
    });

    it('widens gap between ring 1 and ring 2 and sizes square viewport per depth', () => {
        expect(ringRadiusFor(2) - ringRadiusFor(1)).toBeGreaterThanOrEqual(105);
        const s1 = atlasFitSize(1);
        const s2 = atlasFitSize(2);
        const s3 = atlasFitSize(3);
        expect(s1).toBeLessThan(s2);
        expect(s2).toBeLessThan(s3);
        // Portrait mobile (360px) shows depth 2 significantly larger than old 860px landscape box
        expect(computeAtlasViewportTransform(360, 400, s2).fitScale).toBeGreaterThan(0.65);
        expect(computeAtlasViewportTransform(360, 400, s2).offsetX).toBe(0);
    });

    it('anchors the world point under the two-finger midpoint during pinch-zoom and pans 1:1', () => {
        const viewportCenter = { x: 200, y: 300 };
        const fitScale = 0.8;
        const startZoom = 1;
        const startPan = { x: 10, y: -20 };
        const startMid = { x: 260, y: 240 };
        const currMid = { x: 290, y: 270 };

        const zoomed = computePinchTransform({
            startZoom,
            startPan,
            startDist: 100,
            startMid,
            currDist: 200,
            currMid,
            viewportCenter,
            fitScale,
        });
        expect(zoomed.zoom).toBe(2);

        const worldBeforeX = ((startMid.x - viewportCenter.x) / fitScale - startPan.x) / startZoom;
        const worldBeforeY = ((startMid.y - viewportCenter.y) / fitScale - startPan.y) / startZoom;
        const worldAfterX = ((currMid.x - viewportCenter.x) / fitScale - zoomed.pan.x) / zoomed.zoom;
        const worldAfterY = ((currMid.y - viewportCenter.y) / fitScale - zoomed.pan.y) / zoomed.zoom;
        expect(worldAfterX).toBeCloseTo(worldBeforeX, 6);
        expect(worldAfterY).toBeCloseTo(worldBeforeY, 6);

        // Zoom clamping respects exact bounds
        const maxClamped = computePinchTransform({
            startZoom: 3,
            startPan: { x: 0, y: 0 },
            startDist: 50,
            startMid: viewportCenter,
            currDist: 400,
            currMid: viewportCenter,
            viewportCenter,
            fitScale,
        });
        expect(maxClamped.zoom).toBe(ATLAS_MAX_ZOOM);

        const minClamped = computePinchTransform({
            startZoom: 1,
            startPan: { x: 0, y: 0 },
            startDist: 200,
            startMid: viewportCenter,
            currDist: 10,
            currMid: viewportCenter,
            viewportCenter,
            fitScale,
        });
        expect(minClamped.zoom).toBe(ATLAS_MIN_ZOOM);
    });

    it('shortens passive long ring-1 names but always keeps full text when active, zoomed, or ring-1-only', () => {
        expect(
            formatAtlasLabel('Maximilian Schneider', { isPriority: false, distance: 1, zoom: 1, maxDepth: 2 }),
        ).toBe('Maximilian S.');
        expect(
            formatAtlasLabel('Vertrauenspartnerin', { isPriority: false, distance: 1, zoom: 1, maxDepth: 2 }),
        ).toBe('Vertrauens…');
        expect(
            formatAtlasLabel('Maximilian Schneider', { isPriority: true, distance: 1, zoom: 1, maxDepth: 2 }),
        ).toBe('Maximilian Schneider');
        expect(
            formatAtlasLabel('Maximilian Schneider', { isPriority: false, distance: 1, zoom: 1.6, maxDepth: 2 }),
        ).toBe('Maximilian Schneider');
        expect(
            formatAtlasLabel('Maximilian Schneider', { isPriority: false, distance: 1, zoom: 1, maxDepth: 1 }),
        ).toBe('Maximilian Schneider');
    });

    it('nudges overlapping passive labels apart while keeping priority label pinned on top and bounded', () => {
        const labels = layoutAtlasLabels(
            [
                {
                    idx: 1,
                    x: ATLAS_CX + 92,
                    y: ATLAS_CY,
                    r: 9,
                    angle: 0,
                    distance: 1,
                    rawLabel: 'Maximilian Schneider',
                    fontSize: 11.5,
                    isPriority: true,
                },
                {
                    idx: 2,
                    x: ATLAS_CX + 92,
                    y: ATLAS_CY + 2,
                    r: 9,
                    angle: 0.02,
                    distance: 1,
                    rawLabel: 'Sabine Weber',
                    fontSize: 11.5,
                    isPriority: false,
                },
            ],
            [{ idx: 0, x: ATLAS_CX, y: ATLAS_CY, r: 18 }],
            { maxDepth: 2, zoom: 1 },
        );

        expect(labels).toHaveLength(2);
        // Priority label renders last (on top) with full untruncated name
        expect(labels[1].idx).toBe(1);
        expect(labels[1].text).toBe('Maximilian Schneider');
        expect(labels[1].y).toBeCloseTo(ATLAS_CY, 3);
        // Passive label stays shortened and is repelled vertically away from the priority label
        expect(labels[0].idx).toBe(2);
        expect(labels[0].text).toBe('Sabine W.');
        expect(Math.abs(labels[0].y - labels[1].y)).toBeGreaterThan(6);
    });

    it('dodges ring-2 obstacle dots sitting directly behind a passive ring-1 label', () => {
        const ring1X = ATLAS_CX + 92;
        const ring1Y = ATLAS_CY;
        const defaultOutX = ring1X + 19;
        const labels = layoutAtlasLabels(
            [
                {
                    idx: 1,
                    x: ring1X,
                    y: ring1Y,
                    r: 9,
                    angle: 0,
                    distance: 1,
                    rawLabel: 'Alexander',
                    fontSize: 11.5,
                    isPriority: false,
                },
            ],
            [
                { idx: 0, x: ATLAS_CX, y: ATLAS_CY, r: 18 },
                { idx: 3, x: ring1X + 35, y: ring1Y, r: 8 },
            ],
            { maxDepth: 2, zoom: 1 },
        );

        expect(labels).toHaveLength(1);
        // Chosen placement moved away from the blocked outward spot
        expect(Math.hypot(labels[0].x - defaultOutX, labels[0].y - ring1Y)).toBeGreaterThan(10);
    });

    it('formats passive hop-2+ labels across the 3 zoom/density tiers without splitting emojis', () => {
        // Medium zoom or medium density: first word only (<= 8 code points)
        expect(
            formatAtlasLabel('Anna Weber', { isPriority: false, distance: 2, zoom: 1.3, maxDepth: 2, totalNodes: 40 }),
        ).toBe('Anna');
        expect(
            formatAtlasLabel('Maximilian Weber', { isPriority: false, distance: 2, zoom: 1.3, maxDepth: 2, totalNodes: 40 }),
        ).toBe('Maximil…');
        // High zoom or small graph: First L.
        expect(
            formatAtlasLabel('Anna Weber', { isPriority: false, distance: 2, zoom: 1.9, maxDepth: 2, totalNodes: 100 }),
        ).toBe('Anna W.');
        expect(
            formatAtlasLabel('Anna Weber', { isPriority: false, distance: 2, zoom: 1, maxDepth: 2, totalNodes: 20 }),
        ).toBe('Anna W.');
        // Very high zoom or priority: full name
        expect(
            formatAtlasLabel('Anna Weber', { isPriority: false, distance: 2, zoom: 2.5, maxDepth: 2, totalNodes: 100 }),
        ).toBe('Anna Weber');
        expect(
            formatAtlasLabel('Anna Weber', { isPriority: true, distance: 2, zoom: 1, maxDepth: 2, totalNodes: 120 }),
        ).toBe('Anna Weber');
        // Emoji prefix stays intact (no broken surrogate half)
        const truncatedEmoji = formatAtlasLabel('🌸🌸🌸🌸🌸🌸🌸🌸🌸', {
            isPriority: false,
            distance: 2,
            zoom: 1.3,
            maxDepth: 2,
            totalNodes: 40,
        });
        expect(truncatedEmoji).toBe('🌸🌸🌸🌸🌸🌸🌸…');
    });

    it('skips passive hop-2+ labels that still collide with priority or ring-1 labels', () => {
        const labels = layoutAtlasLabels(
            [
                {
                    idx: 1,
                    x: ATLAS_CX + 92,
                    y: ATLAS_CY,
                    r: 9,
                    angle: 0,
                    distance: 1,
                    rawLabel: 'Bob',
                    fontSize: 11.5,
                    isPriority: true,
                },
                {
                    idx: 2,
                    x: ATLAS_CX + 102,
                    y: ATLAS_CY,
                    r: 5,
                    angle: 0,
                    distance: 2,
                    rawLabel: 'Anna Weber',
                    fontSize: 9.5,
                    isPriority: false,
                    isCardOnly: true,
                },
                {
                    idx: 3,
                    x: ATLAS_CX + 102,
                    y: ATLAS_CY - 12,
                    r: 9,
                    angle: 0,
                    distance: 1,
                    rawLabel: 'Clara',
                    fontSize: 11.5,
                    isPriority: true,
                },
                {
                    idx: 4,
                    x: ATLAS_CX + 102,
                    y: ATLAS_CY + 12,
                    r: 9,
                    angle: 0,
                    distance: 1,
                    rawLabel: 'Dave',
                    fontSize: 11.5,
                    isPriority: true,
                },
            ],
            [
                { idx: 0, x: ATLAS_CX, y: ATLAS_CY, r: 18 },
                { idx: 5, x: ATLAS_CX + 130, y: ATLAS_CY, r: 16 },
            ],
            { maxDepth: 2, zoom: 1.3, totalNodes: 40 },
        );

        expect(labels.map((l) => l.idx)).not.toContain(2);
        expect(labels.map((l) => l.idx)).toEqual(expect.arrayContaining([1, 3, 4]));
    });
});
