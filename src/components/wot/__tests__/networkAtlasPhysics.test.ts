import { describe, it, expect } from 'vitest';
import {
    ATLAS_CX,
    ATLAS_CY,
    PHYSICS_MAX_DURATION_MS,
    PHYSICS_MAX_STEPS,
    PHYSICS_MIN_ALPHA,
    TRUST_LEVEL_COLORS,
    buildInitialAtlasPositions,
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
});
