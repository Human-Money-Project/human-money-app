// src/utils/__tests__/marketSearchOrigin.test.ts
import { afterEach, describe, expect, it } from 'vitest';
import {
    clearMarketSearchOrigin,
    formatSearchOriginCoords,
    getMarketSearchOriginStorageKey,
    loadMarketSearchOrigin,
    roundSearchOriginCoord,
    saveMarketSearchOrigin,
} from '../marketSearchOrigin';

describe('marketSearchOrigin', () => {
    afterEach(() => {
        localStorage.clear();
    });

    it('rounds coordinates to 3 decimals and isolates entries strictly per profileId', () => {
        expect(roundSearchOriginCoord(48.137456)).toBe(48.137);
        expect(roundSearchOriginCoord(-0.0001)).toBe(0);

        const savedAlice = saveMarketSearchOrigin('did:key:alice', {
            lat: 48.137456,
            lon: 11.575891,
            label: '  München  ',
            source: 'gps',
        });
        expect(savedAlice).toEqual({
            lat: 48.137,
            lon: 11.576,
            label: 'München',
            source: 'gps',
        });
        expect(formatSearchOriginCoords(savedAlice!)).toBe('48.137, 11.576');

        // Separate profile must NOT see Alice's origin
        expect(loadMarketSearchOrigin('did:key:bob')).toBeNull();
        saveMarketSearchOrigin('did:key:bob', {
            lat: 52.52009,
            lon: 13.40495,
            source: 'manual',
        });

        expect(loadMarketSearchOrigin('did:key:alice')).toEqual(savedAlice);
        expect(loadMarketSearchOrigin('did:key:bob')).toEqual({
            lat: 52.52,
            lon: 13.405,
            source: 'manual',
        });

        clearMarketSearchOrigin('did:key:alice');
        expect(loadMarketSearchOrigin('did:key:alice')).toBeNull();
        expect(loadMarketSearchOrigin('did:key:bob')).not.toBeNull();
    });

    it('refuses to read or write when profileId is empty or whitespace', () => {
        expect(getMarketSearchOriginStorageKey('')).toBeNull();
        expect(getMarketSearchOriginStorageKey('   ')).toBeNull();
        expect(saveMarketSearchOrigin('', { lat: 48.1, lon: 11.5, source: 'gps' })).toBeNull();
        expect(saveMarketSearchOrigin('   ', { lat: 48.1, lon: 11.5, source: 'manual' })).toBeNull();
        expect(localStorage.length).toBe(0);
    });

    it('returns null on malformed JSON, out-of-range coordinates, or unknown source', () => {
        const key = getMarketSearchOriginStorageKey('did:key:alice')!;

        localStorage.setItem(key, '{not valid json');
        expect(loadMarketSearchOrigin('did:key:alice')).toBeNull();

        localStorage.setItem(key, JSON.stringify({ lat: 95, lon: 11.5, source: 'gps' }));
        expect(loadMarketSearchOrigin('did:key:alice')).toBeNull();

        localStorage.setItem(key, JSON.stringify({ lat: 48.1, lon: 11.5, source: 'cloud' }));
        expect(loadMarketSearchOrigin('did:key:alice')).toBeNull();

        expect(
            saveMarketSearchOrigin('did:key:alice', { lat: Number.NaN, lon: 11.5, source: 'gps' }),
        ).toBeNull();
        expect(
            saveMarketSearchOrigin('did:key:alice', { lat: Number.POSITIVE_INFINITY, lon: 11.5, source: 'gps' }),
        ).toBeNull();

        // Whitespace-only label is omitted rather than persisted
        const savedNoLabel = saveMarketSearchOrigin('did:key:alice', {
            lat: 48.137,
            lon: 11.576,
            label: '   ',
            source: 'manual',
        });
        expect(savedNoLabel).toEqual({ lat: 48.137, lon: 11.576, source: 'manual' });
        expect('label' in savedNoLabel!).toBe(false);

        // Storage write errors do not throw
        const origSetItem = Storage.prototype.setItem;
        Storage.prototype.setItem = () => {
            throw new Error('QuotaExceededError');
        };
        try {
            expect(
                saveMarketSearchOrigin('did:key:alice', { lat: 50.1, lon: 8.6, source: 'gps' }),
            ).toEqual({ lat: 50.1, lon: 8.6, source: 'gps' });
        } finally {
            Storage.prototype.setItem = origSetItem;
        }
    });
});
