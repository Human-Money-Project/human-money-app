import React, { useState, useEffect, useRef, useCallback } from 'react';
import { useTranslation } from 'react-i18next';
import jsQR from 'jsqr';
import { QrCode, Camera, Image as ImageIcon, Clipboard, AlertTriangle } from 'lucide-react';
import { ModalShell } from './ModalShell';
import { Button } from './Button';
import { readFromClipboard } from '../../utils/clipboard';
import { logger } from '../../utils/log';
import { withBackgroundLogoutSuppressed } from '../../utils/backgroundLogoutGuard';
import { stringifyError } from '../../utils/errorHelper';

interface BarcodeDetectorInstance {
    detect: (image: HTMLVideoElement | ImageBitmap) => Promise<Array<{ rawValue?: string }>>;
}

type BarcodeDetectorConstructor = new (options?: { formats?: string[] }) => BarcodeDetectorInstance;

const MAX_QR_SCAN_DIMENSION = 1024;

function getScaledScanDimensions(srcWidth: number, srcHeight: number): { width: number; height: number } {
    const longest = Math.max(srcWidth, srcHeight);
    if (longest <= MAX_QR_SCAN_DIMENSION || longest <= 0) {
        return { width: srcWidth, height: srcHeight };
    }
    const scale = MAX_QR_SCAN_DIMENSION / longest;
    return {
        width: Math.max(1, Math.round(srcWidth * scale)),
        height: Math.max(1, Math.round(srcHeight * scale)),
    };
}

function decodeCanvasWithJsQr(
    source: CanvasImageSource,
    srcWidth: number,
    srcHeight: number,
    reusedCanvas: HTMLCanvasElement | null,
    inversionAttempts: 'dontInvert' | 'attemptBoth',
): { raw: string | null; canvas: HTMLCanvasElement | null } {
    if (srcWidth <= 0 || srcHeight <= 0 || typeof document === 'undefined') {
        return { raw: null, canvas: reusedCanvas };
    }
    const canvas = reusedCanvas ?? document.createElement('canvas');
    const { width, height } = getScaledScanDimensions(srcWidth, srcHeight);
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    if (!ctx) {
        return { raw: null, canvas };
    }
    ctx.drawImage(source, 0, 0, width, height);
    const imageData = ctx.getImageData(0, 0, width, height);
    const decoded = jsQR(imageData.data, imageData.width, imageData.height, {
        inversionAttempts,
    });
    const raw = decoded?.data?.trim() || null;
    return { raw, canvas };
}

function loadImageElement(file: Blob): Promise<{ img: HTMLImageElement; cleanup: () => void }> {
    return new Promise((resolve, reject) => {
        if (typeof URL === 'undefined' || typeof URL.createObjectURL !== 'function') {
            reject(new Error('Image decoding is unavailable'));
            return;
        }
        const objectUrl = URL.createObjectURL(file);
        const img = document.createElement('img');
        img.onload = () => resolve({ img, cleanup: () => URL.revokeObjectURL(objectUrl) });
        img.onerror = () => {
            URL.revokeObjectURL(objectUrl);
            reject(new Error('Failed to load image'));
        };
        img.src = objectUrl;
    });
}

/**
 * Sniffs common image formats from file magic bytes so extensionless Android
 * `content://` URIs (e.g. QR screenshots) are still recognized reliably.
 */
export function detectImageMimeFromBytes(bytes: Uint8Array | number[]): string | null {
    const view = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    if (view.length < 4) return null;
    // PNG: 89 50 4E 47 0D 0A 1A 0A
    if (
        view.length >= 8 &&
        view[0] === 0x89 &&
        view[1] === 0x50 &&
        view[2] === 0x4e &&
        view[3] === 0x47 &&
        view[4] === 0x0d &&
        view[5] === 0x0a &&
        view[6] === 0x1a &&
        view[7] === 0x0a
    ) {
        return 'image/png';
    }
    // JPEG: FF D8 FF
    if (view[0] === 0xff && view[1] === 0xd8 && view[2] === 0xff) {
        return 'image/jpeg';
    }
    // WebP: RIFF....WEBP
    if (
        view.length >= 12 &&
        view[0] === 0x52 &&
        view[1] === 0x49 &&
        view[2] === 0x46 &&
        view[3] === 0x46 &&
        view[8] === 0x57 &&
        view[9] === 0x45 &&
        view[10] === 0x42 &&
        view[11] === 0x50
    ) {
        return 'image/webp';
    }
    // GIF: GIF8
    if (view[0] === 0x47 && view[1] === 0x49 && view[2] === 0x46 && view[3] === 0x38) {
        return 'image/gif';
    }
    // BMP: BM
    if (view[0] === 0x42 && view[1] === 0x4d) {
        return 'image/bmp';
    }
    return null;
}

/**
 * Decodes a QR code from an image `Blob` using native `BarcodeDetector` when
 * available, falling back cleanly to `jsQR` (with inversion attempts).
 */
export async function decodeQrFromBlob(
    blob: Blob,
    reusedCanvas: HTMLCanvasElement | null = null,
): Promise<{ raw: string | null; canvas: HTMLCanvasElement | null }> {
    const hasBarcodeDetector = typeof window !== 'undefined' && 'BarcodeDetector' in window;
    if (typeof createImageBitmap === 'function') {
        const bitmap = await createImageBitmap(blob);
        try {
            if (hasBarcodeDetector) {
                try {
                    const Ctor = (window as unknown as { BarcodeDetector: BarcodeDetectorConstructor }).BarcodeDetector;
                    const detector = new Ctor({ formats: ['qr_code'] });
                    const codes = await detector.detect(bitmap);
                    const raw = codes?.[0]?.rawValue?.trim() || null;
                    if (raw) {
                        return { raw, canvas: reusedCanvas };
                    }
                    // Fall back to jsQR if BarcodeDetector returns empty on inverted/low-contrast images
                    return decodeCanvasWithJsQr(bitmap, bitmap.width, bitmap.height, reusedCanvas, 'attemptBoth');
                } catch (err) {
                    logger.info(`BarcodeDetector image scan failed, trying jsQR: ${stringifyError(err)}`);
                    return decodeCanvasWithJsQr(bitmap, bitmap.width, bitmap.height, reusedCanvas, 'attemptBoth');
                }
            }
            return decodeCanvasWithJsQr(bitmap, bitmap.width, bitmap.height, reusedCanvas, 'attemptBoth');
        } finally {
            bitmap.close();
        }
    }
    const { img, cleanup } = await loadImageElement(blob);
    try {
        return decodeCanvasWithJsQr(
            img,
            img.naturalWidth || img.width,
            img.naturalHeight || img.height,
            reusedCanvas,
            'attemptBoth',
        );
    } finally {
        cleanup();
    }
}

export interface QrScannerViewProps {
    active: boolean;
    onScan: (decodedText: string) => void;
    onCameraStateChange?: (state: { unavailable: boolean; error: string | null }) => void;
    showFallbackButtons?: boolean;
    compact?: boolean;
    paused?: boolean;
    stopOnScan?: boolean;
}

export const QrScannerView: React.FC<QrScannerViewProps> = ({
    active,
    onScan,
    onCameraStateChange,
    showFallbackButtons = true,
    compact = false,
    paused = false,
    stopOnScan = true,
}) => {
    const { t } = useTranslation();
    const [cameraError, setCameraError] = useState<string | null>(null);
    const [clipboardError, setClipboardError] = useState<string | null>(null);
    const [isScanningFile, setIsScanningFile] = useState(false);

    const videoRef = useRef<HTMLVideoElement | null>(null);
    const streamRef = useRef<MediaStream | null>(null);
    const scanTimerRef = useRef<number | null>(null);
    const fileInputRef = useRef<HTMLInputElement | null>(null);
    const canvasRef = useRef<HTMLCanvasElement | null>(null);
    const lastScanRef = useRef<{ text: string; atMs: number } | null>(null);

    const hasBarcodeDetector = typeof window !== 'undefined' && 'BarcodeDetector' in window;

    const onScanRef = useRef(onScan);
    const onCameraStateChangeRef = useRef(onCameraStateChange);
    const pausedRef = useRef(paused);
    useEffect(() => {
        onScanRef.current = onScan;
        onCameraStateChangeRef.current = onCameraStateChange;
        pausedRef.current = paused;
    }, [onScan, onCameraStateChange, paused]);

    const stopCamera = useCallback(() => {
        if (scanTimerRef.current) {
            clearTimeout(scanTimerRef.current);
            scanTimerRef.current = null;
        }
        if (streamRef.current) {
            streamRef.current.getTracks().forEach((track) => track.stop());
            streamRef.current = null;
        }
        if (videoRef.current) {
            videoRef.current.srcObject = null;
        }
    }, []);

    useEffect(() => {
        if (!active) {
            stopCamera();
            lastScanRef.current = null;
            setCameraError(null);
            setClipboardError(null);
            onCameraStateChangeRef.current?.({ unavailable: false, error: null });
            return;
        }

        if (typeof navigator === 'undefined' || !navigator.mediaDevices?.getUserMedia) {
            const msg = t('contacts.cameraNotSupported');
            setCameraError(msg);
            onCameraStateChangeRef.current?.({ unavailable: true, error: msg });
            return;
        }

        let effectActive = true;
        let detector: BarcodeDetectorInstance | null = null;

        if (hasBarcodeDetector) {
            try {
                const Ctor = (window as unknown as { BarcodeDetector: BarcodeDetectorConstructor }).BarcodeDetector;
                detector = new Ctor({ formats: ['qr_code'] });
            } catch (err) {
                logger.info(`BarcodeDetector unavailable, using jsQR fallback: ${stringifyError(err)}`);
                detector = null;
            }
        }

        const start = async () => {
            try {
                const stream = await withBackgroundLogoutSuppressed(() =>
                    navigator.mediaDevices.getUserMedia({
                        video: { facingMode: 'environment' },
                    }),
                );
                if (!effectActive) {
                    stream.getTracks().forEach((track) => track.stop());
                    return;
                }
                streamRef.current = stream;
                setCameraError(null);
                onCameraStateChangeRef.current?.({ unavailable: false, error: null });
                if (videoRef.current) {
                    videoRef.current.srcObject = stream;
                    videoRef.current.play().catch(() => {});
                }

                const scanLoop = async () => {
                    if (!effectActive) return;
                    if (!pausedRef.current && videoRef.current && videoRef.current.readyState >= 2) {
                        try {
                            let raw: string | null = null;
                            if (detector) {
                                const codes = await detector.detect(videoRef.current);
                                raw = codes?.[0]?.rawValue?.trim() || null;
                            } else {
                                const res = decodeCanvasWithJsQr(
                                    videoRef.current,
                                    videoRef.current.videoWidth,
                                    videoRef.current.videoHeight,
                                    canvasRef.current,
                                    'dontInvert',
                                );
                                canvasRef.current = res.canvas;
                                raw = res.raw;
                            }
                            if (raw && !pausedRef.current) {
                                if (stopOnScan) {
                                    effectActive = false;
                                    stopCamera();
                                    onScanRef.current(raw);
                                    return;
                                }
                                const now = Date.now();
                                const prev = lastScanRef.current;
                                if (!prev || prev.text !== raw || now - prev.atMs >= 2500) {
                                    lastScanRef.current = { text: raw, atMs: now };
                                    onScanRef.current(raw);
                                }
                            }
                        } catch {
                            // Continue frame polling
                        }
                    }
                    if (effectActive) {
                        scanTimerRef.current = window.setTimeout(scanLoop, 250);
                    }
                };
                scanTimerRef.current = window.setTimeout(scanLoop, 350);
            } catch (err) {
                if (!effectActive) return;
                logger.info(`Camera access denied or unavailable: ${stringifyError(err)}`);
                const msg = t('contacts.cameraAccessDenied');
                setCameraError(msg);
                onCameraStateChangeRef.current?.({ unavailable: true, error: msg });
            }
        };

        void start();

        return () => {
            effectActive = false;
            stopCamera();
        };
    }, [active, hasBarcodeDetector, stopCamera, stopOnScan, t]);

    const handleImageFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
        const file = e.target.files?.[0];
        e.target.value = '';
        if (!file) return;

        setCameraError(null);
        setClipboardError(null);
        setIsScanningFile(true);
        try {
            const res = await decodeQrFromBlob(file, canvasRef.current);
            canvasRef.current = res.canvas;
            if (res.raw) {
                stopCamera();
                onScan(res.raw);
                return;
            }
            setCameraError(t('common.qrImageNoCodeFound'));
        } catch (err) {
            logger.info(`QR image scan failed: ${stringifyError(err)}`);
            setCameraError(t('common.qrImageNoCodeFound'));
        } finally {
            setIsScanningFile(false);
        }
    };

    const handlePasteFallback = async () => {
        setClipboardError(null);
        try {
            const { text, error } = await readFromClipboard();
            if (error || !text || !text.trim()) {
                setClipboardError(t('common.qrClipboardEmpty'));
                return;
            }
            stopCamera();
            onScan(text.trim());
        } catch (err) {
            setClipboardError(stringifyError(err));
        }
    };

    return (
        <div data-testid="qr-scanner-view" className={compact ? 'space-y-2.5' : 'space-y-4'}>
            {cameraError ? (
                compact ? (
                    <div
                        data-testid="qr-scanner-camera-error"
                        className="px-3.5 py-2.5 rounded-2xl border border-amber-200 bg-amber-50/80 text-amber-900 text-xs flex items-center gap-2"
                    >
                        <AlertTriangle size={15} className="text-amber-600 shrink-0" />
                        <span className="font-medium leading-snug">{cameraError}</span>
                    </div>
                ) : (
                    <div
                        data-testid="qr-scanner-camera-error"
                        className="p-4 rounded-2xl border border-amber-200 bg-amber-50/80 text-amber-900 text-xs flex items-start gap-2.5"
                    >
                        <AlertTriangle size={16} className="text-amber-600 shrink-0 mt-0.5" />
                        <div className="space-y-1">
                            <p className="font-bold">{cameraError}</p>
                            <p className="text-[11px] opacity-85">{t('common.qrFallbackHint')}</p>
                        </div>
                    </div>
                )
            ) : (
                <div
                    data-testid="qr-scanner-viewport"
                    className={`relative rounded-2xl overflow-hidden bg-slate-950 aspect-square w-full mx-auto flex items-center justify-center border border-theme-subtle ${
                        compact ? 'max-w-[230px] sm:max-w-[250px]' : 'max-w-[320px]'
                    }`}
                >
                    <video
                        ref={videoRef}
                        playsInline
                        muted
                        className="w-full h-full object-cover"
                    />
                    <div className={`pointer-events-none absolute border-2 border-white/50 rounded-2xl ${compact ? 'inset-4' : 'inset-6'}`} />
                    <div className="absolute bottom-2.5 left-1/2 -translate-x-1/2 max-w-[calc(100%-1.5rem)] px-3 py-1 rounded-full bg-black/60 text-white text-[11px] font-medium flex items-center gap-1.5">
                        <Camera size={12} className="shrink-0" />
                        <span className="truncate">{t('common.qrPointCameraHint')}</span>
                    </div>
                </div>
            )}

            {showFallbackButtons && (
                <>
                    {clipboardError && (
                        <p className="text-xs font-semibold text-rose-600">{clipboardError}</p>
                    )}

                    <div className="flex flex-wrap gap-2">
                        <input
                            ref={fileInputRef}
                            type="file"
                            accept="image/*"
                            onChange={handleImageFileChange}
                            className="hidden"
                        />
                        <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            disabled={isScanningFile}
                            onClick={() => fileInputRef.current?.click()}
                            data-testid="qr-scanner-image-btn"
                            className="flex-1 gap-1.5 text-xs"
                        >
                            <ImageIcon size={14} />
                            <span>{t('common.qrChooseImageBtn')}</span>
                        </Button>
                        <Button
                            type="button"
                            variant={cameraError ? 'primary' : 'outline'}
                            size="sm"
                            onClick={handlePasteFallback}
                            data-testid="qr-scanner-paste-btn"
                            className="flex-1 gap-1.5 text-xs"
                        >
                            <Clipboard size={14} />
                            <span>{t('common.qrPasteClipboardBtn')}</span>
                        </Button>
                    </div>
                </>
            )}
        </div>
    );
};

export interface QrScannerModalProps {
    isOpen: boolean;
    onClose: () => void;
    onScan: (decodedText: string) => void;
    title?: string;
    hint?: string;
}

export const QrScannerModal: React.FC<QrScannerModalProps> = ({
    isOpen,
    onClose,
    onScan,
    title,
    hint,
}) => {
    const { t } = useTranslation();

    return (
        <ModalShell
            isOpen={isOpen}
            onClose={onClose}
            maxWidth="md"
            title={
                <div className="flex items-center gap-2.5">
                    <div className="w-9 h-9 rounded-xl bg-theme-primary/10 text-theme-primary flex items-center justify-center">
                        <QrCode size={18} />
                    </div>
                    <div>
                        <h3 className="text-base font-bold text-theme-secondary">
                            {title || t('common.scanQrCode')}
                        </h3>
                        {hint && <p className="text-xs text-theme-light">{hint}</p>}
                    </div>
                </div>
            }
            footer={
                <div className="flex items-center justify-end w-full">
                    <Button type="button" variant="secondary" size="sm" onClick={onClose}>
                        {t('common.close')}
                    </Button>
                </div>
            }
        >
            <QrScannerView
                active={isOpen}
                showFallbackButtons={true}
                onScan={(raw) => {
                    onScan(raw);
                    onClose();
                }}
            />
        </ModalShell>
    );
};
