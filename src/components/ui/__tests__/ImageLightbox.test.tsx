import { useState } from 'react';
import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { handleMobileBack } from '../../../utils/mobileBackHandler';
import { ModalShell } from '../ModalShell';
import { ImageLightbox, LightboxImageItem } from '../ImageLightbox';

const SAMPLE_IMAGES: LightboxImageItem[] = [
    { id: 'img-1', src: 'data:image/webp;base64,img1', alt: 'Bild 1' },
    { id: 'img-2', src: 'data:image/webp;base64,img2', alt: 'Bild 2' },
    { id: 'img-3', src: 'data:image/webp;base64,img3', alt: 'Bild 3' },
];

describe('ImageLightbox', () => {
    it('consumes Escape and Android back in LIFO order without closing parent ModalShell', () => {
        const onModalClose = vi.fn();

        const Harness = () => {
            const [activeId, setActiveId] = useState<string | null>('img-1');
            return (
                <ModalShell isOpen={true} onClose={onModalClose} title="Parent Modal">
                    <button type="button" data-testid="reopen-btn" onClick={() => setActiveId('img-1')}>
                        Open
                    </button>
                    <ImageLightbox
                        images={SAMPLE_IMAGES}
                        activeId={activeId}
                        onActiveIdChange={setActiveId}
                        onClose={() => setActiveId(null)}
                    />
                </ModalShell>
            );
        };

        render(<Harness />);
        expect(screen.getByTestId('image-lightbox')).toBeInTheDocument();

        // First Escape closes only the lightbox
        fireEvent.keyDown(window, { key: 'Escape' });
        expect(screen.queryByTestId('image-lightbox')).not.toBeInTheDocument();
        expect(onModalClose).not.toHaveBeenCalled();

        // Re-open and verify Android back closes only the lightbox first
        fireEvent.click(screen.getByTestId('reopen-btn'));
        expect(screen.getByTestId('image-lightbox')).toBeInTheDocument();
        act(() => {
            expect(handleMobileBack()).toBe(true);
        });
        expect(screen.queryByTestId('image-lightbox')).not.toBeInTheDocument();
        expect(onModalClose).not.toHaveBeenCalled();

        // Next back closes the parent ModalShell
        act(() => {
            expect(handleMobileBack()).toBe(true);
        });
        expect(onModalClose).toHaveBeenCalledTimes(1);
    });

    it('hides navigation for a single image, stays below SessionLockScreen z-index, and closes on backdrop click only', () => {
        const onClose = vi.fn();
        render(
            <ImageLightbox
                images={[SAMPLE_IMAGES[0]]}
                activeId="img-1"
                onActiveIdChange={vi.fn()}
                onClose={onClose}
            />,
        );

        const lightbox = screen.getByTestId('image-lightbox');
        expect(lightbox).toHaveClass('z-[105]');
        expect(screen.queryByTestId('image-lightbox-prev')).not.toBeInTheDocument();
        expect(screen.queryByTestId('image-lightbox-next')).not.toBeInTheDocument();
        expect(screen.queryByTestId('image-lightbox-counter')).not.toBeInTheDocument();

        // Clicking image itself must not close
        fireEvent.click(screen.getByTestId('image-lightbox-img'));
        expect(onClose).not.toHaveBeenCalled();

        // Clicking backdrop closes
        fireEvent.click(lightbox);
        expect(onClose).toHaveBeenCalledTimes(1);
    });

    it('pages across multiple images via buttons, arrow keys, and horizontal swipe while ignoring vertical swipe', () => {
        const Harness = () => {
            const [activeId, setActiveId] = useState<string | null>('img-1');
            return (
                <ImageLightbox
                    images={SAMPLE_IMAGES}
                    activeId={activeId}
                    onActiveIdChange={setActiveId}
                    onClose={() => setActiveId(null)}
                />
            );
        };

        render(<Harness />);
        expect(screen.getByTestId('image-lightbox-counter')).toHaveTextContent('1 / 3');
        expect(screen.getByTestId('image-lightbox-img')).toHaveAttribute('src', 'data:image/webp;base64,img1');

        // Next button -> img-2 (focus stays on next button rather than jumping back to close)
        const nextBtn = screen.getByTestId('image-lightbox-next');
        nextBtn.focus();
        expect(document.activeElement).toBe(nextBtn);
        fireEvent.click(nextBtn);
        expect(screen.getByTestId('image-lightbox-counter')).toHaveTextContent('2 / 3');
        expect(screen.getByTestId('image-lightbox-img')).toHaveAttribute('src', 'data:image/webp;base64,img2');
        expect(document.activeElement).toBe(nextBtn);

        // ArrowRight -> img-3, then wraps to img-1
        fireEvent.keyDown(window, { key: 'ArrowRight' });
        expect(screen.getByTestId('image-lightbox-counter')).toHaveTextContent('3 / 3');
        fireEvent.keyDown(window, { key: 'ArrowRight' });
        expect(screen.getByTestId('image-lightbox-counter')).toHaveTextContent('1 / 3');

        // ArrowLeft wraps back to img-3
        fireEvent.keyDown(window, { key: 'ArrowLeft' });
        expect(screen.getByTestId('image-lightbox-counter')).toHaveTextContent('3 / 3');

        // Horizontal swipe left -> next (img-1)
        const lightbox = screen.getByTestId('image-lightbox');
        fireEvent.touchStart(lightbox, { touches: [{ clientX: 220, clientY: 200 }] });
        fireEvent.touchEnd(lightbox, { changedTouches: [{ clientX: 110, clientY: 202 }] });
        expect(screen.getByTestId('image-lightbox-counter')).toHaveTextContent('1 / 3');

        // Horizontal swipe right -> prev (img-3)
        fireEvent.touchStart(lightbox, { touches: [{ clientX: 100, clientY: 200 }] });
        fireEvent.touchEnd(lightbox, { changedTouches: [{ clientX: 210, clientY: 205 }] });
        expect(screen.getByTestId('image-lightbox-counter')).toHaveTextContent('3 / 3');

        // Vertical swipe must not change image
        fireEvent.touchStart(lightbox, { touches: [{ clientX: 150, clientY: 100 }] });
        fireEvent.touchEnd(lightbox, { changedTouches: [{ clientX: 155, clientY: 240 }] });
        expect(screen.getByTestId('image-lightbox-counter')).toHaveTextContent('3 / 3');
    });

    it('yields Escape and arrow keys to a higher dialog mounted above the lightbox even after parent re-renders', () => {
        const onTopClose = vi.fn();

        const Harness = () => {
            const [activeId, setActiveId] = useState<string | null>('img-1');
            const [topOpen, setTopOpen] = useState(true);
            return (
                <>
                    <ImageLightbox
                        images={SAMPLE_IMAGES}
                        activeId={activeId}
                        onActiveIdChange={setActiveId}
                        onClose={() => setActiveId(null)}
                    />
                    <ModalShell
                        isOpen={topOpen}
                        layer="auth"
                        onClose={() => {
                            onTopClose();
                            setTopOpen(false);
                        }}
                        title="Top Auth Modal"
                    >
                        <input data-testid="top-modal-input" type="text" defaultValue="abc" />
                    </ModalShell>
                </>
            );
        };

        render(<Harness />);
        expect(screen.getByTestId('image-lightbox')).toBeInTheDocument();

        // ArrowRight inside higher dialog input must NOT page the lightbox behind it
        const input = screen.getByTestId('top-modal-input');
        input.focus();
        fireEvent.keyDown(input, { key: 'ArrowRight' });
        expect(screen.getByTestId('image-lightbox-counter')).toHaveTextContent('1 / 3');

        // Escape must close the higher auth dialog first, NOT the lightbox underneath
        fireEvent.keyDown(window, { key: 'Escape' });
        expect(onTopClose).toHaveBeenCalledTimes(1);
        expect(screen.getByTestId('image-lightbox')).toBeInTheDocument();

        // Second Escape closes the now-topmost lightbox
        fireEvent.keyDown(window, { key: 'Escape' });
        expect(screen.queryByTestId('image-lightbox')).not.toBeInTheDocument();
    });
});
