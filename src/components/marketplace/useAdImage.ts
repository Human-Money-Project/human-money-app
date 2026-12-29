import { useCallback, useEffect, useState } from 'react';
import { marketService } from '../../services/marketService';
import { isMeteredOrCellularConnection } from '../../utils/networkStatus';

const MAX_AD_IMAGE_CACHE_ENTRIES = 128;
const adImageCache = new Map<string, string | null>();

export function clearAdImageCache(): void {
    adImageCache.clear();
}

function setAdImageCacheEntry(key: string, value: string | null): void {
    if (adImageCache.has(key)) {
        adImageCache.delete(key);
    } else if (adImageCache.size >= MAX_AD_IMAGE_CACHE_ENTRIES) {
        const oldestKey = adImageCache.keys().next().value;
        if (oldestKey !== undefined) {
            adImageCache.delete(oldestKey);
        }
    }
    adImageCache.set(key, value);
}

export interface UseAdImageParams {
    ownerDid: string;
    imageToken?: string | null;
    isOwn?: boolean;
    authorHops?: number;
    mediaAutoLoadMaxHops: number;
    wifiOnly: boolean;
    forceLoad?: boolean;
}

export function useAdImage({
    ownerDid,
    imageToken,
    isOwn,
    authorHops,
    mediaAutoLoadMaxHops,
    wifiOnly,
    forceLoad = false,
}: UseAdImageParams) {
    const effectiveAuthorHops = isOwn ? 0 : (authorHops ?? 1);
    const isWifiBlocked = Boolean(!isOwn && wifiOnly && isMeteredOrCellularConnection());
    const shouldAutoLoad = Boolean(
        isOwn || (!isWifiBlocked && effectiveAuthorHops <= mediaAutoLoadMaxHops),
    );
    const imageCacheKey = imageToken ? `${ownerDid}:${imageToken}` : null;
    const [manualLoadedKey, setManualLoadedKey] = useState<string | null>(null);
    const manualLoadRequested = Boolean(
        forceLoad || (imageCacheKey && manualLoadedKey === imageCacheKey),
    );

    const [imageUri, setImageUri] = useState<string | null>(() => {
        if (!imageToken) return null;
        return adImageCache.get(`${ownerDid}:${imageToken}`) ?? null;
    });
    const [imageFailed, setImageFailed] = useState<boolean>(() => {
        if (!imageToken) return false;
        const cached = adImageCache.get(`${ownerDid}:${imageToken}`);
        return cached === null && adImageCache.has(`${ownerDid}:${imageToken}`);
    });
    const [isImageLoading, setIsImageLoading] = useState<boolean>(false);

    useEffect(() => {
        if (!imageToken) {
            setImageUri(null);
            setImageFailed(false);
            setIsImageLoading(false);
            return;
        }

        const cacheKey = `${ownerDid}:${imageToken}`;
        if (adImageCache.has(cacheKey)) {
            const cached = adImageCache.get(cacheKey);
            if (cached) {
                setImageUri(cached);
                setImageFailed(false);
                setIsImageLoading(false);
                return;
            }
        }

        if (!shouldAutoLoad && !manualLoadRequested) {
            setImageUri(null);
            setImageFailed(false);
            setIsImageLoading(false);
            return;
        }

        let isMounted = true;
        setImageUri(null);
        setImageFailed(false);
        setIsImageLoading(true);
        marketService
            .getAdImage(ownerDid, imageToken)
            .then((res) => {
                if (res) {
                    setAdImageCacheEntry(cacheKey, res);
                }
                if (!isMounted) return;
                setIsImageLoading(false);
                if (res) {
                    setImageUri(res);
                    setImageFailed(false);
                } else {
                    setImageUri(null);
                    setImageFailed(true);
                }
            })
            .catch(() => {
                if (!isMounted) return;
                setIsImageLoading(false);
                setImageUri(null);
                setImageFailed(true);
            });

        return () => {
            isMounted = false;
        };
    }, [ownerDid, imageToken, shouldAutoLoad, manualLoadRequested]);

    const requestManualLoad = useCallback(() => {
        if (imageCacheKey) {
            setManualLoadedKey(imageCacheKey);
        }
    }, [imageCacheKey]);

    const markImageFailed = useCallback(() => {
        setImageFailed(true);
    }, []);

    return {
        imageUri,
        imageFailed,
        isImageLoading,
        shouldAutoLoad,
        isWifiBlocked,
        manualLoadRequested,
        requestManualLoad,
        markImageFailed,
    };
}
