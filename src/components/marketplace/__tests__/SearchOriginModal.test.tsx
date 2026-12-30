// src/components/marketplace/__tests__/SearchOriginModal.test.tsx
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { SearchOriginModal } from '../SearchOriginModal';
import * as geoUtils from '../../../utils/geoUtils';
import * as clipboardUtils from '../../../utils/clipboard';

vi.mock('../../../utils/clipboard', () => ({
    copyToClipboard: vi.fn(),
}));

describe('SearchOriginModal', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        vi.mocked(clipboardUtils.copyToClipboard).mockResolvedValue(true);
    });

    it('renders markerOnly offline preview without a misleading km radius label and copies rounded coords', async () => {
        render(
            <SearchOriginModal
                isOpen
                onClose={vi.fn()}
                effectiveOrigin={{ lat: 48.137, lon: 11.576, label: 'München', source: 'card' }}
                hasStoredOrigin={false}
                profileGeoEmpty={false}
                onSaveOrigin={vi.fn()}
            />,
        );

        expect(screen.getByTestId('search-origin-place-label')).toHaveTextContent('München');
        expect(screen.getByTestId('search-origin-coords')).toHaveTextContent('48.137, 11.576');
        expect(screen.getByTestId('geo-map-marker-only')).toBeInTheDocument();
        expect(screen.queryByTestId('geo-map-radius-label')).not.toBeInTheDocument();

        fireEvent.click(screen.getByTestId('search-origin-copy-coords-btn'));
        await waitFor(() => {
            expect(clipboardUtils.copyToClipboard).toHaveBeenCalledWith('48.137, 11.576');
        });
        expect(screen.queryByTestId('search-origin-copy-fallback')).not.toBeInTheDocument();
    });

    it('shows a selectable fallback input when clipboard write fails', async () => {
        vi.mocked(clipboardUtils.copyToClipboard).mockResolvedValueOnce(false);
        render(
            <SearchOriginModal
                isOpen
                onClose={vi.fn()}
                effectiveOrigin={{ lat: 52.52, lon: 13.405, label: 'Berlin', source: 'manual' }}
                hasStoredOrigin
                profileGeoEmpty={false}
                onSaveOrigin={vi.fn()}
            />,
        );

        fireEvent.click(screen.getByTestId('search-origin-copy-coords-btn'));
        const fallbackInput = await screen.findByTestId('search-origin-copy-fallback-input');
        expect(fallbackInput).toHaveValue('52.520, 13.405');
    });

    it('opens GeoPlacePicker without autofocus and without calling Nominatim when GPS fails', async () => {
        const gpsSpy = vi
            .spyOn(geoUtils, 'getCurrentDeviceCoordinates')
            .mockRejectedValueOnce(new geoUtils.GeoLocationError('locationDisabled', 'GPS off'));
        const nominatimSpy = vi.spyOn(geoUtils, 'searchPlacesNominatim');

        try {
            render(
                <SearchOriginModal
                    isOpen
                    onClose={vi.fn()}
                    effectiveOrigin={{ lat: 52.52, lon: 13.405, label: 'Berlin', source: 'card' }}
                    hasStoredOrigin={false}
                    profileGeoEmpty={false}
                    onSaveOrigin={vi.fn()}
                />,
            );

            fireEvent.click(screen.getByTestId('search-origin-gps-btn'));
            expect(await screen.findByTestId('search-origin-gps-error')).toBeInTheDocument();
            expect(screen.getByTestId('search-origin-picker')).toBeInTheDocument();
            expect(screen.getByTestId('geo-picker-inline-hint')).toBeInTheDocument();
            expect(screen.getByTestId('geo-place-search-input')).not.toHaveFocus();
            expect(nominatimSpy).not.toHaveBeenCalled();
        } finally {
            gpsSpy.mockRestore();
            nominatimSpy.mockRestore();
        }
    });

    it('only triggers onApplyAsPrimaryRegion on explicit click and allows resetting stored origin', async () => {
        const onSaveOrigin = vi.fn();
        const onResetOrigin = vi.fn();
        const onApplyAsPrimaryRegion = vi.fn().mockResolvedValue(undefined);

        render(
            <SearchOriginModal
                isOpen
                onClose={vi.fn()}
                effectiveOrigin={{ lat: 50.937, lon: 6.96, label: 'Köln', source: 'manual' }}
                hasStoredOrigin
                profileGeoEmpty
                onSaveOrigin={onSaveOrigin}
                onResetOrigin={onResetOrigin}
                onApplyAsPrimaryRegion={onApplyAsPrimaryRegion}
            />,
        );

        expect(screen.getByTestId('search-origin-local-only-banner')).toBeInTheDocument();
        expect(onApplyAsPrimaryRegion).not.toHaveBeenCalled();

        fireEvent.click(screen.getByTestId('search-origin-apply-primary-btn'));
        await waitFor(() => {
            expect(onApplyAsPrimaryRegion).toHaveBeenCalledWith({
                lat: 50.937,
                lon: 6.96,
                label: 'Köln',
                source: 'manual',
            });
        });

        fireEvent.click(screen.getByTestId('search-origin-reset-btn'));
        expect(onResetOrigin).toHaveBeenCalledTimes(1);
    });

    it('keeps GeoPlacePicker open when effectiveOrigin gets a new object reference while the modal stays open', () => {
        const { rerender } = render(
            <SearchOriginModal
                isOpen
                onClose={vi.fn()}
                effectiveOrigin={{ lat: 52.52, lon: 13.405, label: 'Berlin', source: 'card' }}
                hasStoredOrigin={false}
                profileGeoEmpty={false}
                onSaveOrigin={vi.fn()}
            />,
        );

        fireEvent.click(screen.getByTestId('search-origin-change-place-btn'));
        fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: '50667' } });

        // Simulate background refresh passing a fresh object reference with identical coords
        rerender(
            <SearchOriginModal
                isOpen
                onClose={vi.fn()}
                effectiveOrigin={{ lat: 52.52, lon: 13.405, label: 'Berlin', source: 'card' }}
                hasStoredOrigin={false}
                profileGeoEmpty={false}
                onSaveOrigin={vi.fn()}
            />,
        );

        expect(screen.getByTestId('search-origin-picker')).toBeInTheDocument();
        expect(screen.getByTestId('geo-place-search-input')).toHaveValue('50667');
    });

    it('resolves nearest offline city on GPS success and keeps picker open if save returns false', async () => {
        const gpsSpy = vi
            .spyOn(geoUtils, 'getCurrentDeviceCoordinates')
            .mockResolvedValueOnce({ lat: 48.1372, lon: 11.5755 })
            .mockResolvedValueOnce({ lat: 0, lon: 0 });
        const onSaveOrigin = vi.fn().mockReturnValueOnce(true).mockReturnValueOnce(false);

        try {
            const { rerender } = render(
                <SearchOriginModal
                    isOpen
                    onClose={vi.fn()}
                    effectiveOrigin={null}
                    hasStoredOrigin={false}
                    profileGeoEmpty
                    onSaveOrigin={onSaveOrigin}
                />,
            );

            fireEvent.click(screen.getByTestId('search-origin-gps-btn'));
            await waitFor(() => {
                expect(onSaveOrigin).toHaveBeenCalledWith({
                    lat: 48.1372,
                    lon: 11.5755,
                    label: 'München',
                    source: 'gps',
                });
            });
            expect(screen.queryByTestId('search-origin-picker')).not.toBeInTheDocument();

            // Reopen with empty origin -> GPS far from any reference city omits label; failed save keeps picker open
            rerender(
                <SearchOriginModal
                    isOpen={false}
                    onClose={vi.fn()}
                    effectiveOrigin={null}
                    hasStoredOrigin={false}
                    profileGeoEmpty
                    onSaveOrigin={onSaveOrigin}
                />,
            );
            rerender(
                <SearchOriginModal
                    isOpen
                    onClose={vi.fn()}
                    effectiveOrigin={null}
                    hasStoredOrigin={false}
                    profileGeoEmpty
                    onSaveOrigin={onSaveOrigin}
                />,
            );
            fireEvent.click(screen.getByTestId('search-origin-gps-btn'));
            await waitFor(() => {
                expect(onSaveOrigin).toHaveBeenLastCalledWith({
                    lat: 0,
                    lon: 0,
                    source: 'gps',
                });
            });
            expect(screen.getByTestId('search-origin-picker')).toBeInTheDocument();
        } finally {
            gpsSpy.mockRestore();
        }
    });
});
