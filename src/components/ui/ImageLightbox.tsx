import React, { useCallback, useEffect, useRef } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { ChevronLeft, ChevronRight, X } from 'lucide-react';
import { registerBackHandler } from '../../utils/mobileBackHandler';

export interface LightboxImageItem {
    id: string;
    src: string;
    alt: string;
}

export interface ImageLightboxProps {
    images: LightboxImageItem[];
    activeId: string | null;
    onActiveIdChange: (id: string) => void;
    onClose: () => void;
    onImageError?: (id: string) => void;
    ariaLabel?: string;
}

function getDialogZIndex(dialogEl: Element): number {
    for (const candidate of [dialogEl, dialogEl.parentElement]) {
        if (!candidate) continue;
        const computed = window.getComputedStyle(candidate).zIndex;
        if (computed && computed !== 'auto') {
            const parsed = Number(computed);
            if (Number.isFinite(parsed)) return parsed;
        }
        const classStr = typeof candidate.className === 'string' ? candidate.className : '';
        const match = classStr.match(/\bz-\[(\d+)\]/);
        if (match) return Number(match[1]);
    }
    return 0;
}

/**
 * Full-viewport image lightbox rendered above standard ModalShell dialogs (z-[105])
 * and below SessionLockScreen (z-[115]). Supports Escape (capture + stopImmediatePropagation),
 * Android LIFO back navigation, arrow-key paging, and horizontal touch swipe.
 */
export const ImageLightbox: React.FC<ImageLightboxProps> = ({
    images,
    activeId,
    onActiveIdChange,
    onClose,
    onImageError,
    ariaLabel,
}) => {
    const { t } = useTranslation();
    const dialogRef = useRef<HTMLDivElement | null>(null);
    const closeBtnRef = useRef<HTMLButtonElement | null>(null);
    const touchStartRef = useRef<{ x: number; y: number } | null>(null);

    const isOpen = Boolean(activeId !== null && images.length > 0);
    const resolvedIndex = isOpen
        ? Math.max(0, images.findIndex((item) => item.id === activeId))
        : -1;
    const activeItem = isOpen ? images[resolvedIndex] : null;
    const hasMultiple = images.length > 1;

    const goPrev = useCallback(() => {
        if (images.length <= 1) return;
        const prevIdx = (resolvedIndex - 1 + images.length) % images.length;
        onActiveIdChange(images[prevIdx].id);
    }, [images, resolvedIndex, onActiveIdChange]);

    const goNext = useCallback(() => {
        if (images.length <= 1) return;
        const nextIdx = (resolvedIndex + 1) % images.length;
        onActiveIdChange(images[nextIdx].id);
    }, [images, resolvedIndex, onActiveIdChange]);

    const handlersRef = useRef({ onClose, goPrev, goNext, hasMultiple });
    handlersRef.current = { onClose, goPrev, goNext, hasMultiple };

    useEffect(() => {
        if (!isOpen) return;

        const previousActive = document.activeElement as HTMLElement | null;
        closeBtnRef.current?.focus();

        const handleKeyDown = (event: KeyboardEvent) => {
            const selfDialog = dialogRef.current;
            if (selfDialog) {
                const dialogs = Array.from(document.querySelectorAll('[role="dialog"][aria-modal="true"]'));
                const selfIdx = dialogs.indexOf(selfDialog);
                const selfZ = getDialogZIndex(selfDialog);
                const hasHigherDialog = dialogs.some((dlg, idx) => {
                    if (dlg === selfDialog) return false;
                    const z = getDialogZIndex(dlg);
                    return z > selfZ || (z === selfZ && idx > selfIdx);
                });
                if (hasHigherDialog) return;
            }
            const targetEl = event.target instanceof Element ? event.target : null;
            if (targetEl?.closest('input, textarea, select, [contenteditable="true"]')) return;
            const targetDialog = targetEl?.closest('[role="dialog"]');
            if (targetDialog && targetDialog !== selfDialog) return;

            const { onClose: close, goPrev: prev, goNext: next, hasMultiple: multi } = handlersRef.current;
            if (event.key === 'Escape') {
                event.preventDefault();
                event.stopImmediatePropagation();
                close();
            } else if (event.key === 'ArrowLeft' && multi) {
                event.preventDefault();
                event.stopImmediatePropagation();
                prev();
            } else if (event.key === 'ArrowRight' && multi) {
                event.preventDefault();
                event.stopImmediatePropagation();
                next();
            }
        };

        window.addEventListener('keydown', handleKeyDown, true);
        const unregisterBack = registerBackHandler(() => {
            handlersRef.current.onClose();
            return true;
        });

        return () => {
            window.removeEventListener('keydown', handleKeyDown, true);
            unregisterBack();
            if (previousActive && previousActive.isConnected) {
                previousActive.focus();
            }
        };
    }, [isOpen]);

    if (!isOpen || !activeItem) return null;

    const handleTouchStart = (e: React.TouchEvent<HTMLDivElement>) => {
        if (!hasMultiple || e.touches.length !== 1) {
            touchStartRef.current = null;
            return;
        }
        touchStartRef.current = {
            x: e.touches[0].clientX,
            y: e.touches[0].clientY,
        };
    };

    const handleTouchEnd = (e: React.TouchEvent<HTMLDivElement>) => {
        const start = touchStartRef.current;
        touchStartRef.current = null;
        if (!start || !hasMultiple || e.changedTouches.length !== 1) return;
        const dx = e.changedTouches[0].clientX - start.x;
        const dy = e.changedTouches[0].clientY - start.y;
        if (Math.abs(dx) >= 45 && Math.abs(dx) > Math.abs(dy) * 1.2) {
            if (dx < 0) goNext();
            else goPrev();
        }
    };

    const overlay = (
        <div
            ref={dialogRef}
            role="dialog"
            aria-modal="true"
            aria-label={ariaLabel || t('marketplace.imageGalleryLabel', 'Bildergalerie')}
            data-testid="image-lightbox"
            onClick={(e) => {
                e.stopPropagation();
                onClose();
            }}
            onTouchStart={handleTouchStart}
            onTouchEnd={handleTouchEnd}
            className="fixed inset-0 z-[105] bg-black/85 backdrop-blur-sm flex flex-col justify-between p-3 sm:p-6 select-none animate-in fade-in duration-150"
        >
            {/* Top controls bar */}
            <div className="flex items-center justify-between gap-3 shrink-0">
                <div className="min-w-0">
                    {hasMultiple && (
                        <span
                            data-testid="image-lightbox-counter"
                            onClick={(e) => e.stopPropagation()}
                            className="inline-flex items-center px-3 py-1 rounded-full bg-white/15 text-white text-xs font-semibold tracking-wide"
                        >
                            {resolvedIndex + 1} / {images.length}
                        </span>
                    )}
                </div>
                <button
                    ref={closeBtnRef}
                    type="button"
                    data-testid="image-lightbox-close"
                    onClick={(e) => {
                        e.stopPropagation();
                        onClose();
                    }}
                    aria-label={t('common.close', 'Schließen')}
                    className="p-2.5 rounded-full bg-white/15 hover:bg-white/25 text-white transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/70"
                >
                    <X size={20} />
                </button>
            </div>

            {/* Center stage with prev / image / next */}
            <div className="relative flex-1 min-h-0 flex items-center justify-center my-2">
                {hasMultiple && (
                    <button
                        type="button"
                        data-testid="image-lightbox-prev"
                        onClick={(e) => {
                            e.stopPropagation();
                            goPrev();
                        }}
                        aria-label={t('common.previousImage', 'Vorheriges Bild')}
                        className="absolute left-1 sm:left-3 z-10 p-2.5 rounded-full bg-black/50 hover:bg-black/75 text-white border border-white/20 transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/70"
                    >
                        <ChevronLeft size={22} />
                    </button>
                )}

                <img
                    src={activeItem.src}
                    alt={activeItem.alt}
                    data-testid="image-lightbox-img"
                    onClick={(e) => e.stopPropagation()}
                    onError={() => onImageError?.(activeItem.id)}
                    className="max-w-[92vw] max-h-[82dvh] w-auto h-auto object-contain rounded-xl shadow-2xl"
                />

                {hasMultiple && (
                    <button
                        type="button"
                        data-testid="image-lightbox-next"
                        onClick={(e) => {
                            e.stopPropagation();
                            goNext();
                        }}
                        aria-label={t('common.nextImage', 'Nächstes Bild')}
                        className="absolute right-1 sm:right-3 z-10 p-2.5 rounded-full bg-black/50 hover:bg-black/75 text-white border border-white/20 transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/70"
                    >
                        <ChevronRight size={22} />
                    </button>
                )}
            </div>

            {/* Bottom spacer for visual vertical centering */}
            <div className="h-6 shrink-0" aria-hidden="true" />
        </div>
    );

    return typeof document !== 'undefined' && document.body
        ? createPortal(overlay, document.body)
        : overlay;
};
