import type { TFunction } from 'i18next';
import { marketService } from '../../services/marketService';
import { postService } from '../../services/postService';
import { showTransientSyncToast, summarizeSyncResults } from '../../utils/syncEvents';

/**
 * Triggers market and inbox channel sync and surfaces unified transient toast feedback.
 */
export async function runManualSyncChannelsWithFeedback(t: TFunction): Promise<void> {
    const [mktRes, postRes] = await Promise.allSettled([
        marketService.syncMarketChannels(),
        postService.syncPostChannels(),
    ]);
    const mkt = mktRes.status === 'fulfilled' ? mktRes.value : null;
    const post = postRes.status === 'fulfilled' ? postRes.value : null;
    const summary = summarizeSyncResults(mkt, post);
    const { hasUpdates, skippedWifiOnly, errors: allErrors, hasQuotaExceeded } = summary;
    const allFailed = mktRes.status === 'rejected' && postRes.status === 'rejected';
    const hasPartialErrors =
        mktRes.status === 'rejected' ||
        postRes.status === 'rejected' ||
        allErrors.length > 0;

    if (hasQuotaExceeded && !hasUpdates) {
        showTransientSyncToast({
            message: t(
                'common.syncQuotaExceededToast',
                'Sync-Speicher voll – bitte weiteren Gemeinschaftsserver einrichten.',
            ),
            variant: 'error',
        });
    } else if (allFailed || (!hasUpdates && hasPartialErrors)) {
        showTransientSyncToast({
            message: t(
                'common.syncErrorToast',
                'Abruf fehlgeschlagen – offline oder Online-Postfach nicht erreichbar.',
            ),
            variant: 'error',
        });
    } else if (!hasUpdates && skippedWifiOnly) {
        showTransientSyncToast({
            message: t(
                'marketplace.syncSkippedWifi',
                'Synchronisation übersprungen (nur im WLAN aktiv)',
            ),
            variant: 'info',
        });
    } else if (!hasUpdates) {
        showTransientSyncToast({
            message: t('common.syncUpToDateToast', 'Alles aktuell – keine neuen Einträge.'),
            variant: 'info',
        });
    }
}
