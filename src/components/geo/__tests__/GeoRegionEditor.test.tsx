import { render, screen, fireEvent, waitFor, act, within } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { useState } from 'react';
import { GeoRegionEditor } from '../GeoRegionEditor';
import { UiModeProvider } from '../../../context/UiModeContext';
import * as geoUtils from '../../../utils/geoUtils';
import * as externalLinks from '../../../utils/externalLinks';

function ControlledEditor({
    initialGeo = [] as string[],
    addressForShortcut,
}: {
    initialGeo?: string[];
    addressForShortcut?: { city?: string; zipCode?: string; country?: string };
}) {
    const [geo, setGeo] = useState<string[]>(initialGeo);
    return (
        <div>
            <GeoRegionEditor geo={geo} onChange={setGeo} addressForShortcut={addressForShortcut} />
            <output data-testid="controlled-geo-output">{JSON.stringify(geo)}</output>
        </div>
    );
}

describe('GeoRegionEditor', () => {
    beforeEach(() => {
        vi.restoreAllMocks();
    });

    afterEach(() => {
        vi.unstubAllGlobals();
    });

    it('resolves offline cities with 0 fetch calls, renders offline SVG preview, and rerolls deterministically around the origin anchor', async () => {
        const fetchSpy = vi.spyOn(globalThis, 'fetch');
        let rollCount = 0;
        const randomSpy = vi
            .spyOn(globalThis.crypto, 'getRandomValues')
            .mockImplementation(<T extends ArrayBufferView | null>(arr: T): T => {
                if (arr instanceof Uint32Array) {
                    rollCount += 1;
                    // Give each sequential roll (city pick, tier switch, explicit reroll) a distinct direction
                    arr[0] = rollCount % 2 === 0 ? 0xd000_0000 : 0x6000_0000;
                    arr[1] = rollCount % 3 === 0 ? 0x0000_0000 : rollCount % 2 === 0 ? 0x8000_0000 : 0x4000_0000;
                }
                return arr;
            });

        try {
            render(
                <UiModeProvider initialMode="simple">
                    <ControlledEditor />
                </UiModeProvider>,
            );

            expect(screen.getByTestId('geo-empty-recommendation')).toBeInTheDocument();

            // Type Erfurt -> offline suggestion appears immediately without fetch
            fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Erfurt' } });
            const cityBtn = await screen.findByTestId('geo-offline-city-Erfurt');
            fireEvent.click(cityBtn);

            expect(fetchSpy).not.toHaveBeenCalled();
            expect(screen.getByTestId('offline-geo-map-preview')).toBeInTheDocument();
            expect(screen.getByTestId('geo-reroll-0')).toBeInTheDocument();

            const firstValue = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]')[0] as string;
            const parsedFirst = geoUtils.parseGeoCircle(firstValue)!;
            expect(parsedFirst.radiusKm).toBe(5);
            expect(geoUtils.haversineKm(50.98, 11.03, parsedFirst.lat, parsedFirst.lon)).toBeLessThanOrEqual(
                0.5 * 5 + 1.6,
            );

            // Switch radius tier to 80 km while ephemeral anchor is in RAM
            fireEvent.click(screen.getByTestId('geo-tier-0-80'));
            const updated80 = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]')[0] as string;
            const parsed80 = geoUtils.parseGeoCircle(updated80)!;
            expect(parsed80.radiusKm).toBe(80);
            expect(geoUtils.haversineKm(50.98, 11.03, parsed80.lat, parsed80.lon)).toBeLessThanOrEqual(
                0.5 * 80 + 1.6,
            );

            // Click "Neu platzieren" -> rerolls around the original Erfurt anchor with new center
            fireEvent.click(screen.getByTestId('geo-reroll-0'));
            const rerolled = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]')[0] as string;
            const parsedRerolled = geoUtils.parseGeoCircle(rerolled)!;
            expect(rerolled).not.toBe(updated80);
            expect(parsedRerolled.radiusKm).toBe(80);
            expect(geoUtils.haversineKm(50.98, 11.03, parsedRerolled.lat, parsedRerolled.lon)).toBeLessThanOrEqual(
                0.5 * 80 + 1.6,
            );

            // OpenStreetMap check link uses openStrictHttpsUrl with zoom matching radius
            const openSpy = vi.spyOn(externalLinks, 'openStrictHttpsUrl').mockResolvedValue(true);
            fireEvent.click(screen.getByTestId('geo-osm-check-0'));
            expect(openSpy).toHaveBeenCalledWith(
                expect.stringMatching(/^https:\/\/www\.openstreetmap\.org\/#map=8\//),
            );
        } finally {
            randomSpy.mockRestore();
        }
    });

    it('prevents random-walk when editing a previously saved region without an ephemeral anchor and starts collapsed', () => {
        render(
            <UiModeProvider initialMode="expert">
                <ControlledEditor initialGeo={['51.11:10.93:5']} />
            </UiModeProvider>,
        );

        // Starts collapsed with compact summary when a saved region already exists
        expect(screen.getByTestId('profile-geo-summary')).toBeInTheDocument();
        expect(screen.queryByTestId('geo-region-disclosure-content')).not.toBeInTheDocument();

        fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
        expect(screen.getByTestId('geo-region-disclosure-content')).toBeInTheDocument();

        // Without an in-RAM origin anchor, "Neu platzieren" is hidden and changing tier preserves exact center
        expect(screen.queryByTestId('geo-reroll-0')).not.toBeInTheDocument();
        fireEvent.click(screen.getByTestId('geo-tier-0-20'));
        expect(JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]')).toEqual([
            '51.11:10.93:20',
        ]);

        // Custom radius 1..500 km in Expert mode also preserves center
        fireEvent.change(screen.getByTestId('geo-custom-radius-input-0'), { target: { value: '1' } });
        fireEvent.click(screen.getByTestId('geo-custom-radius-apply-0'));
        expect(JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]')).toEqual([
            '51.11:10.93:1',
        ]);
    });

    it('disambiguates multiple Nominatim candidates and applies privacy jitter on offline GPS', async () => {
        vi.spyOn(geoUtils, 'searchPlacesNominatim').mockResolvedValueOnce([
            { displayName: 'Gebesee, Thüringen, Deutschland', shortLabel: 'Gebesee, Thüringen, Deutschland', lat: 51.1139, lon: 10.9347 },
            { displayName: 'Gebesee-Süd, Thüringen, Deutschland', shortLabel: 'Gebesee-Süd, Thüringen', lat: 51.09, lon: 10.94 },
        ]);
        const gpsSpy = vi.spyOn(geoUtils, 'getCurrentDeviceCoordinates').mockResolvedValueOnce({
            lat: 48.1371,
            lon: 11.5761,
        });

        render(
            <UiModeProvider initialMode="simple">
                <ControlledEditor />
            </UiModeProvider>,
        );

        fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Gebesee' } });
        fireEvent.click(screen.getByTestId('geo-online-search-btn'));

        expect(await screen.findByTestId('geo-online-results')).toBeInTheDocument();
        fireEvent.click(screen.getByTestId('geo-online-candidate-0'));

        await waitFor(() => {
            expect(screen.getByTestId('geo-recognized-banner')).toHaveTextContent('Gebesee');
        });

        // Add second area via offline GPS
        fireEvent.click(screen.getByTestId('geo-add-another-btn'));
        fireEvent.click(screen.getByTestId('geo-gps-btn'));
        await waitFor(() => {
            expect(gpsSpy).toHaveBeenCalledTimes(1);
            expect(gpsSpy).toHaveBeenCalledWith(
                expect.objectContaining({
                    mode: 'region',
                    signal: expect.any(AbortSignal),
                }),
            );
            const entries = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]') as string[];
            expect(entries).toHaveLength(2);
            const second = geoUtils.parseGeoCircle(entries[1])!;
            expect(geoUtils.haversineKm(48.1371, 11.5761, second.lat, second.lon)).toBeLessThanOrEqual(
                0.5 * 5 + 1.6,
            );
        });
    });

    it('renders translated GeoLocationError and settings button on Android when location is disabled', async () => {
        const originalUa = navigator.userAgent;
        const openSpy = vi.fn(() => true);
        Object.defineProperty(navigator, 'userAgent', {
            value: 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36',
            configurable: true,
        });
        window.HumocoAndroidBridge = {
            isAvailable: () => true,
            requestDeviceLocation: vi.fn(() => true),
            openAndroidSettings: openSpy,
        };
        vi.spyOn(geoUtils, 'getCurrentDeviceCoordinates').mockRejectedValueOnce(
            new geoUtils.GeoLocationError('locationDisabled'),
        );

        try {
            render(
                <UiModeProvider initialMode="simple">
                    <ControlledEditor />
                </UiModeProvider>,
            );
            fireEvent.click(screen.getByTestId('geo-gps-btn'));
            expect(await screen.findByTestId('profile-geo-error')).toBeInTheDocument();
            fireEvent.click(screen.getByTestId('location-open-settings-btn'));
            expect(openSpy).toHaveBeenCalledWith('location');
        } finally {
            delete window.HumocoAndroidBridge;
            Object.defineProperty(navigator, 'userAgent', {
                value: originalUa,
                configurable: true,
            });
        }
    });

    it('supports exact centering banner without random offset only when explicitly enabled in Expert mode', async () => {
        vi.spyOn(geoUtils, 'getCurrentDeviceCoordinates').mockResolvedValueOnce({
            lat: 51.1139,
            lon: 10.9347,
        });

        render(
            <UiModeProvider initialMode="expert">
                <ControlledEditor />
            </UiModeProvider>,
        );

        fireEvent.click(screen.getByTestId('geo-exact-center-checkbox'));
        fireEvent.click(screen.getByTestId('geo-gps-btn'));

        await waitFor(() => {
            expect(JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]')).toEqual([
                '51.11:10.93:5',
            ]);
            expect(screen.getByTestId('geo-recognized-banner')).toHaveTextContent(/exakter Mittelpunkt|exact center/i);
        });
    });

    it('drops stale async Nominatim completions when the user picks an offline city first', async () => {
        let resolveSearch!: (value: geoUtils.NominatimPlaceCandidate[]) => void;
        let capturedSignal: AbortSignal | undefined;
        vi.spyOn(geoUtils, 'searchPlacesNominatim').mockImplementation((_q, opts) => {
            capturedSignal = opts?.signal;
            return new Promise((resolve) => {
                resolveSearch = resolve;
            });
        });

        render(
            <UiModeProvider initialMode="simple">
                <ControlledEditor />
            </UiModeProvider>,
        );

        // 1. Start online Nominatim search (stays pending)
        fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Berlin' } });
        fireEvent.click(screen.getByTestId('geo-online-search-btn'));
        expect(screen.getByTestId('profile-geo-locating')).toBeInTheDocument();

        // 2. Before Nominatim resolves, user selects offline Erfurt
        fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Erfurt' } });
        fireEvent.click(await screen.findByTestId('geo-offline-city-Erfurt'));
        expect(capturedSignal?.aborted).toBe(true);

        const afterOffline = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]') as string[];
        expect(afterOffline).toHaveLength(1);
        const erfurtCircle = geoUtils.parseGeoCircle(afterOffline[0])!;
        expect(geoUtils.haversineKm(50.98, 11.03, erfurtCircle.lat, erfurtCircle.lon)).toBeLessThan(10);

        // 3. Stale Nominatim promise resolves later -> flush async continuations and verify offline choice is untouched
        await act(async () => {
            resolveSearch([{ displayName: 'Munich', shortLabel: 'Munich, DE', lat: 48.14, lon: 11.58 }]);
            await Promise.resolve();
            await Promise.resolve();
        });
        const finalEntries = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]') as string[];
        expect(finalEntries).toEqual(afterOffline);
        expect(screen.getByTestId('geo-recognized-banner')).not.toHaveTextContent('Munich');
    });

    it('rejects false-positive offline substring matches on address shortcut and enforces the 3-region limit', async () => {
        const searchSpy = vi.spyOn(geoUtils, 'searchPlacesNominatim').mockResolvedValueOnce([
            { displayName: 'Berlstedt, Thüringen, Deutschland', shortLabel: 'Berlstedt, Thüringen, Deutschland', lat: 51.06, lon: 11.24 },
        ]);

        // Substring "Berl" + "DE" must NOT match "Berlin" offline; falls back to Nominatim
        const { unmount } = render(
            <UiModeProvider initialMode="simple">
                <ControlledEditor addressForShortcut={{ city: 'Berl', country: 'DE' }} />
            </UiModeProvider>,
        );
        fireEvent.click(screen.getByTestId('geo-from-address-btn'));
        await waitFor(() => {
            expect(searchSpy).toHaveBeenCalledWith('Berl, DE', expect.objectContaining({ limit: 5 }));
            const entries = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]') as string[];
            expect(entries).toHaveLength(1);
            const berlstedt = geoUtils.parseGeoCircle(entries[0])!;
            expect(geoUtils.haversineKm(51.06, 11.24, berlstedt.lat, berlstedt.lon)).toBeLessThan(10);
        });
        unmount();

        // Exact offline match ("Berlin", "DE") resolves with 0 online calls, and 3-entry cap blocks manual 4th entry
        searchSpy.mockClear();
        render(
            <UiModeProvider initialMode="expert">
                <ControlledEditor
                    initialGeo={['52.52:13.4:5', '48.14:11.58:20']}
                    addressForShortcut={{ city: 'Berlin', country: 'DE' }}
                />
            </UiModeProvider>,
        );
        fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
        fireEvent.click(screen.getByTestId('geo-add-another-btn'));
        fireEvent.change(screen.getByTestId('geo-manual-input'), { target: { value: '50.98:11.03:5' } });
        fireEvent.click(screen.getByTestId('geo-manual-add-btn'));

        const maxed = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]') as string[];
        expect(maxed).toEqual(['52.52:13.4:5', '48.14:11.58:20', '50.98:11.03:5']);
        expect(screen.queryByTestId('geo-add-another-btn')).not.toBeInTheDocument();
        expect(screen.queryByTestId('geo-picker-panel')).not.toBeInTheDocument();
    });

    it('supports map zoom controls monotonically down to <= 2 km scale and resets zoom on tier change and reset button', () => {
        render(
            <UiModeProvider initialMode="simple">
                <ControlledEditor initialGeo={['51.11:10.93:5']} />
            </UiModeProvider>,
        );

        fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
        const parseScaleKm = () => {
            const txt = screen.getByTestId('geo-map-scale-label').textContent || '';
            const match = txt.match(/^(\d+(?:\.\d+)?)\s*km$/i);
            expect(match, `Invalid scale label "${txt}"`).not.toBeNull();
            return Number(match![1]);
        };

        const initialScale = parseScaleKm();
        expect(initialScale).toBeGreaterThan(0);
        expect(initialScale).toBeLessThanOrEqual(10);
        expect(screen.queryByTestId('geo-map-zoom-reset')).not.toBeInTheDocument();

        // Zoom in twice (default index 2 -> 3 -> 4; at index 4 or 5 clamp disables zoom-in)
        fireEvent.click(screen.getByTestId('geo-map-zoom-in'));
        fireEvent.click(screen.getByTestId('geo-map-zoom-in'));
        if (!(screen.getByTestId('geo-map-zoom-in') as HTMLButtonElement).disabled) {
            fireEvent.click(screen.getByTestId('geo-map-zoom-in'));
        }
        const zoomedInScale = parseScaleKm();
        expect(zoomedInScale).toBeGreaterThan(0);
        expect(zoomedInScale).toBeLessThan(initialScale);
        expect(zoomedInScale).toBeLessThanOrEqual(2);
        expect(screen.getByTestId('geo-map-zoom-in')).toBeDisabled();
        expect(screen.getByTestId('geo-map-zoom-reset')).toBeInTheDocument();

        // Changing radius tier resets zoom back to auto-fit
        fireEvent.click(screen.getByTestId('geo-tier-0-80'));
        expect(screen.queryByTestId('geo-map-zoom-reset')).not.toBeInTheDocument();
        const scaleAfterTier80 = parseScaleKm();
        expect(scaleAfterTier80).toBeGreaterThanOrEqual(20);

        // Zoom out strictly widens scale, and reset restores exact auto-fit scale
        fireEvent.click(screen.getByTestId('geo-map-zoom-out'));
        expect(screen.getByTestId('geo-map-zoom-reset')).toBeInTheDocument();
        const zoomedOutScale = parseScaleKm();
        expect(zoomedOutScale).toBeGreaterThan(scaleAfterTier80);

        fireEvent.click(screen.getByTestId('geo-map-zoom-reset'));
        expect(screen.queryByTestId('geo-map-zoom-reset')).not.toBeInTheDocument();
        expect(parseScaleKm()).toBe(scaleAfterTier80);
    });

    it('toggles privacy explanation disclosure independently without leaking raw data', () => {
        render(
            <UiModeProvider initialMode="simple">
                <ControlledEditor initialGeo={['51.11:10.93:5']} />
            </UiModeProvider>,
        );

        fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
        expect(screen.queryByTestId('geo-privacy-info-body')).not.toBeInTheDocument();
        fireEvent.click(screen.getByTestId('geo-privacy-info-toggle'));
        expect(screen.getByTestId('geo-privacy-info-body')).toBeInTheDocument();
        fireEvent.click(screen.getByTestId('geo-privacy-info-toggle'));
        expect(screen.queryByTestId('geo-privacy-info-body')).not.toBeInTheDocument();
    });

    it('collapses automatically on async hydration when untouched, and allows manual collapsing even when empty', () => {
        const onChange = vi.fn();
        const { unmount } = render(
            <UiModeProvider initialMode="simple">
                <GeoRegionEditor geo={[]} onChange={onChange} />
            </UiModeProvider>,
        );

        // Empty starts open and can actually be collapsed manually
        expect(screen.getByTestId('geo-region-disclosure-content')).toBeInTheDocument();
        fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
        expect(screen.queryByTestId('geo-region-disclosure-content')).not.toBeInTheDocument();
        unmount();

        // Untouched mount with [] followed by async hydration of saved geo collapses automatically
        const { rerender: rerenderHydration } = render(
            <UiModeProvider initialMode="simple">
                <GeoRegionEditor geo={[]} onChange={onChange} />
            </UiModeProvider>,
        );
        expect(screen.getByTestId('geo-region-disclosure-content')).toBeInTheDocument();

        rerenderHydration(
            <UiModeProvider initialMode="simple">
                <GeoRegionEditor geo={['51.11:10.93:5']} onChange={onChange} />
            </UiModeProvider>,
        );
        expect(screen.queryByTestId('geo-region-disclosure-content')).not.toBeInTheDocument();
        expect(screen.getByTestId('profile-geo-summary')).toBeInTheDocument();
    });

    it('isolates per-region exactCenter privacy mode across regions and clears stale banner on resize', async () => {
        const randomSpy = vi
            .spyOn(globalThis.crypto, 'getRandomValues')
            .mockImplementation(<T extends ArrayBufferView | null>(arr: T): T => {
                if (arr instanceof Uint32Array) {
                    arr[0] = 0xc000_0000;
                    arr[1] = 0x2000_0000;
                }
                return arr;
            });

        try {
            render(
                <UiModeProvider initialMode="expert">
                    <ControlledEditor />
                </UiModeProvider>,
            );

            // 1. Add private home region 0 (Erfurt 50.98:11.04) with exactCenter=false
            fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Erfurt' } });
            fireEvent.click(await screen.findByTestId('geo-offline-city-Erfurt'));
            expect(screen.getByTestId('geo-recognized-banner')).toBeInTheDocument();

            // 2. Open picker for region 1 (public storefront), enable exactCenter=true, pick Berlin
            fireEvent.click(screen.getByTestId('geo-add-another-btn'));
            fireEvent.click(screen.getByTestId('geo-exact-center-checkbox'));
            fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Berlin' } });
            fireEvent.click(await screen.findByTestId('geo-offline-city-Berlin'));

            const afterTwo = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]') as string[];
            expect(afterTwo).toHaveLength(2);
            expect(afterTwo[1]).toBe('52.52:13.41:5');

            // exactCenter checkbox must reset for any subsequent picker open
            fireEvent.click(screen.getByTestId('geo-add-another-btn'));
            expect(screen.getByTestId('geo-exact-center-checkbox')).not.toBeChecked();

            // 3. Even if exactCenter is currently checked in the open picker, resizing private region 0 MUST stay jittered
            // Default tiered cap at 80 km is 4 km (u ~= 0.75 -> ~3.46 km before rounding), well above 0.
            fireEvent.click(screen.getByTestId('geo-exact-center-checkbox'));
            fireEvent.click(screen.getByTestId('geo-tier-0-80'));
            const afterResize = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]') as string[];
            expect(afterResize[0]).not.toBe('50.98:11.04:80');
            const resized0 = geoUtils.parseGeoCircle(afterResize[0])!;
            expect(resized0.radiusKm).toBe(80);
            const resizedDist = geoUtils.haversineKm(50.98, 11.04, resized0.lat, resized0.lon);
            expect(resizedDist).toBeGreaterThan(1);
            expect(resizedDist).toBeLessThanOrEqual(4.9);
            expect(screen.queryByTestId('geo-recognized-banner')).not.toBeInTheDocument();

            // 4. Conversely, unchecking exactCenter and resizing exact storefront region 1 preserves exact center
            fireEvent.click(screen.getByTestId('geo-exact-center-checkbox'));
            fireEvent.click(screen.getByTestId('geo-tier-1-20'));
            const afterExactResize = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]') as string[];
            expect(afterExactResize[1]).toBe('52.52:13.41:20');
        } finally {
            randomSpy.mockRestore();
        }
    });

    it('keeps editor open after first selection, shows public jittered label in banner, and writes zero localStorage entries', async () => {
        localStorage.clear();
        vi.spyOn(geoUtils, 'searchPlacesNominatim').mockResolvedValueOnce([
            { displayName: 'Gebesee, Thüringen, Deutschland', shortLabel: 'Gebesee, Thüringen, Deutschland', lat: 51.1139, lon: 10.9347 },
        ]);

        render(
            <UiModeProvider initialMode="simple">
                <ControlledEditor />
            </UiModeProvider>,
        );

        fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Gebesee' } });
        fireEvent.click(screen.getByTestId('geo-online-search-btn'));

        const banner = await screen.findByTestId('geo-recognized-banner');
        expect(banner).toHaveTextContent(/Gebesee/);
        expect(banner).toHaveTextContent(/Sömmerda|Erfurt|Bad Langensalza|Gotha/i);

        // Stays expanded right after first pick so user can inspect/zoom the map
        expect(screen.getByTestId('geo-region-disclosure-content')).toBeInTheDocument();
        expect(screen.getByTestId('offline-geo-map-preview')).toBeInTheDocument();

        // Strict privacy invariant: zero localStorage persistence of raw place names
        expect(localStorage.length).toBe(0);
        const emitted = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]') as string[];
        expect(emitted).toHaveLength(1);
        expect(geoUtils.isValidGeoEntry(emitted[0])).toBe(true);
    });

    it('renders an independent mini-map inside each region card for multiple regions with separate zoom and single anchor legend', () => {
        const randomSpy = vi
            .spyOn(globalThis.crypto, 'getRandomValues')
            .mockImplementation(<T extends ArrayBufferView | null>(arr: T): T => {
                if (arr instanceof Uint32Array) {
                    arr.fill(0x6000_0000);
                }
                return arr;
            });
        try {
            render(
                <UiModeProvider initialMode="simple">
                    <ControlledEditor />
                </UiModeProvider>,
            );

            // Region 1: Erfurt (starts at default 5 km; no pre-selection tiles before picking a place)
            expect(screen.queryByTestId('geo-default-tier-20')).not.toBeInTheDocument();
            fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Erfurt' } });
            fireEvent.click(screen.getByTestId('geo-offline-city-Erfurt'));

            // Region 2: Berlin (choose city first, then switch to 20 km on its region card)
            fireEvent.click(screen.getByTestId('geo-add-another-btn'));
            fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Berlin' } });
            fireEvent.click(screen.getByTestId('geo-offline-city-Berlin'));
            fireEvent.click(screen.getByTestId('geo-tier-1-20'));

            // Region 3: Hamburg (choose city first, then switch to 80 km on its region card)
            fireEvent.click(screen.getByTestId('geo-add-another-btn'));
            fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Hamburg' } });
            fireEvent.click(screen.getByTestId('geo-offline-city-Hamburg'));
            fireEvent.click(screen.getByTestId('geo-tier-2-80'));

            const card0 = screen.getByTestId('geo-region-card-0');
            const card1 = screen.getByTestId('geo-region-card-1');
            const card2 = screen.getByTestId('geo-region-card-2');

            const map0 = within(card0).getByTestId('offline-geo-map-preview');
            const map1 = within(card1).getByTestId('offline-geo-map-preview');
            const map2 = within(card2).getByTestId('offline-geo-map-preview');

            expect(screen.getAllByTestId('offline-geo-map-preview')).toHaveLength(3);
            expect(within(map0).getByText('5 km')).toBeInTheDocument();
            expect(within(map1).getByText('20 km')).toBeInTheDocument();
            expect(within(map2).getByText('80 km')).toBeInTheDocument();

            // Independent zoom state: zooming in card 0 shows reset only inside card 0
            fireEvent.click(within(map0).getByTestId('geo-map-zoom-in'));
            expect(within(map0).getByTestId('geo-map-zoom-reset')).toBeInTheDocument();
            expect(within(map1).queryByTestId('geo-map-zoom-reset')).not.toBeInTheDocument();
            expect(within(map2).queryByTestId('geo-map-zoom-reset')).not.toBeInTheDocument();

            // Anchor legend is rendered exactly once for all anchored regions
            expect(screen.getAllByTestId('geo-anchor-legend')).toHaveLength(1);
        } finally {
            randomSpy.mockRestore();
        }
    });

    it('wraps GPS, address-shortcut, and online-search buttons cleanly inside narrow mobile widths', () => {
        render(
            <UiModeProvider initialMode="simple">
                <ControlledEditor
                    initialGeo={[]}
                    addressForShortcut={{ city: 'Berlin', country: 'DE' }}
                />
            </UiModeProvider>,
        );

        for (const testId of ['geo-gps-btn', 'geo-from-address-btn', 'geo-online-search-btn']) {
            const btn = screen.getByTestId(testId);
            expect(btn.className).toContain('max-w-full');
            expect(btn.className).toContain('whitespace-normal');
            expect(btn.className).toContain('text-center');
        }
    });

    it('renders larger map viewBox height and HTML offline badge outside SVG', () => {
        render(
            <UiModeProvider initialMode="simple">
                <ControlledEditor initialGeo={['50.98:11.03:20']} />
            </UiModeProvider>,
        );

        fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
        const preview = screen.getByTestId('offline-geo-map-preview');
        const svg = preview.querySelector('svg[viewBox^="0 0 640"]');
        expect(svg).not.toBeNull();
        expect(svg?.getAttribute('viewBox')).toBe('0 0 640 360');
        const offlineBadge = within(preview).getByTestId('geo-map-offline-badge');
        expect(offlineBadge.tagName.toLowerCase()).not.toBe('text');
        expect(svg?.contains(offlineBadge)).toBe(false);
    });

    it('shows PLZ online hint, triggers Enter online search with countryHint, supports X clear, and keeps search state across collapse', async () => {
        const nominatimSpy = vi
            .spyOn(geoUtils, 'searchPlacesNominatim')
            .mockResolvedValue([
                {
                    displayName: '50667 Köln, Deutschland',
                    shortLabel: 'Köln, DE',
                    lat: 50.9375,
                    lon: 6.9603,
                },
            ]);
        const onPendingSearchChange = vi.fn();

        try {
            render(
                <UiModeProvider initialMode="simple">
                    <GeoRegionEditor
                        geo={[]}
                        onChange={vi.fn()}
                        addressForShortcut={{ country: 'Deutschland' }}
                        onPendingSearchChange={onPendingSearchChange}
                    />
                </UiModeProvider>,
            );

            const input = screen.getByTestId('geo-place-search-input');
            // Empty Enter must NOT trigger any online request
            fireEvent.keyDown(input, { key: 'Enter' });
            expect(nominatimSpy).not.toHaveBeenCalled();

            // Pure PLZ shows specific PLZ hint and keeps pending state even when collapsed
            fireEvent.change(input, { target: { value: '50667' } });
            expect(screen.getByTestId('geo-plz-online-hint')).toBeInTheDocument();
            expect(screen.getByTestId('geo-online-search-btn')).not.toBeDisabled();
            expect(onPendingSearchChange).toHaveBeenLastCalledWith({
                hasText: true,
                isSearching: false,
                query: '50667',
            });

            fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
            expect(onPendingSearchChange).toHaveBeenLastCalledWith({
                hasText: true,
                isSearching: false,
                query: '50667',
            });

            fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
            expect(screen.getByTestId('geo-place-search-input')).toHaveValue('50667');

            // Pressing Enter appends countryHint for pure PLZ queries
            fireEvent.keyDown(screen.getByTestId('geo-place-search-input'), { key: 'Enter' });
            await waitFor(() => {
                expect(nominatimSpy).toHaveBeenCalledWith(
                    '50667, Deutschland',
                    expect.objectContaining({ limit: 5 }),
                );
            });

            // Non-PLZ unknown query shows generic offline-miss hint and clear X resets it
            fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Zzyzxville' } });
            expect(screen.getByTestId('geo-offline-empty-hint')).toBeInTheDocument();
            expect(screen.queryByTestId('geo-plz-online-hint')).not.toBeInTheDocument();

            fireEvent.click(screen.getByTestId('geo-place-search-clear-btn'));
            expect(screen.getByTestId('geo-place-search-input')).toHaveValue('');
            expect(onPendingSearchChange).toHaveBeenLastCalledWith({
                hasText: false,
                isSearching: false,
                query: '',
            });
        } finally {
            nominatimSpy.mockRestore();
        }
    });

    it('uses wider 0.5*R jitter when strongProtection is checked under Advanced', () => {
        const randomSpy = vi
            .spyOn(globalThis.crypto, 'getRandomValues')
            .mockImplementation(<T extends ArrayBufferView | null>(arr: T): T => {
                if (arr instanceof Uint32Array) {
                    arr[0] = 0xc000_0000; // u = 0.75
                    arr[1] = 0x4000_0000; // due east
                }
                return arr;
            });

        try {
            render(
                <UiModeProvider initialMode="expert">
                    <ControlledEditor initialGeo={[]} />
                </UiModeProvider>,
            );

            fireEvent.click(screen.getByTestId('geo-strong-protection-checkbox'));
            fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Erfurt' } });
            fireEvent.click(screen.getByTestId('geo-offline-city-Erfurt'));
            fireEvent.click(screen.getByTestId('geo-tier-0-80'));

            const out = JSON.parse(screen.getByTestId('controlled-geo-output').textContent || '[]') as string[];
            const resized = geoUtils.parseGeoCircle(out[0])!;
            const dist = geoUtils.haversineKm(50.98, 11.04, resized.lat, resized.lon);
            // Default cap at 80 km is 4 km; strongProtection uses 0.5 * 80 * sqrt(0.75) ~= 34.6 km
            expect(dist).toBeGreaterThan(20);
            expect(dist).toBeLessThanOrEqual(40.9);
            expect(screen.getByTestId('geo-radius-explanation-0')).toBeInTheDocument();
        } finally {
            randomSpy.mockRestore();
        }
    });

    it('aborts an in-flight online search when selecting an offline city so stale responses cannot overwrite it', async () => {
        let resolveOnline!: (value: geoUtils.NominatimPlaceCandidate[]) => void;
        let capturedSignal: AbortSignal | undefined;
        const nominatimSpy = vi
            .spyOn(geoUtils, 'searchPlacesNominatim')
            .mockImplementationOnce((_q, opts) => {
                capturedSignal = opts?.signal;
                return new Promise((resolve) => {
                    resolveOnline = resolve;
                });
            });
        const onChange = vi.fn();

        try {
            render(
                <UiModeProvider initialMode="simple">
                    <GeoRegionEditor geo={[]} onChange={onChange} />
                </UiModeProvider>,
            );

            const input = screen.getByTestId('geo-place-search-input');
            fireEvent.change(input, { target: { value: 'Berlin' } });
            fireEvent.keyDown(input, { key: 'Enter' });
            expect(nominatimSpy).toHaveBeenCalledTimes(1);

            fireEvent.click(screen.getByTestId('geo-offline-city-Berlin'));
            expect(capturedSignal?.aborted).toBe(true);
            expect(onChange).toHaveBeenCalledTimes(1);

            // Late online response must be flushed via act and ignored completely
            await act(async () => {
                resolveOnline([
                    { displayName: 'Berlin, US', shortLabel: 'Berlin, US', lat: 44.46, lon: -71.18 },
                ]);
                await Promise.resolve();
            });
            expect(onChange).toHaveBeenCalledTimes(1);
            expect(screen.queryByTestId('geo-online-results')).not.toBeInTheDocument();
        } finally {
            nominatimSpy.mockRestore();
        }
    });

    it('focuses the search input after re-expanding a collapsed section when expandSignal and focusSignal increment', () => {
        const { rerender } = render(
            <UiModeProvider initialMode="simple">
                <GeoRegionEditor geo={[]} onChange={vi.fn()} expandSignal={0} focusSignal={0} />
            </UiModeProvider>,
        );

        fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: '50667' } });
        fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
        expect(screen.queryByTestId('geo-place-search-input')).not.toBeInTheDocument();

        rerender(
            <UiModeProvider initialMode="simple">
                <GeoRegionEditor geo={[]} onChange={vi.fn()} expandSignal={1} focusSignal={1} />
            </UiModeProvider>,
        );

        const reExpandedInput = screen.getByTestId('geo-place-search-input');
        expect(reExpandedInput).toHaveValue('50667');
        expect(reExpandedInput).toHaveFocus();
    });
});
