import { Dispatch, MutableRefObject, SetStateAction, useCallback, useEffect, useRef } from 'react';
import { listen } from '@tauri-apps/api/event';
import { useTranslation } from 'react-i18next';
import { marketService } from '../../services/marketService';
import { rateLimitManager } from '../../sync/rateLimitManager';
import { dispatchBackupUpdated, updateNetworkStatus } from '../../sync/syncBridge';
import {
    FrontendAutoBackupStatusDto,
    FrontendBackupSyncResult,
    FrontendMarketSyncResult,
    FrontendMyMarketProfile,
    FrontendPostSyncResult,
    FrontendSyncConnectStatus,
} from '../../types';
import { APP_EVENTS, emitAppEvent } from '../../utils/appEvents';
import { translateError } from '../../utils/errorHelper';
import { detectIsWifiConnection } from '../../utils/networkStatus';
import { formatSyncHostLabel } from '../../utils/syncUrl';
import {
    MY_PROFILE_UPDATED_EVENT,
    dispatchMarketSyncEvents,
    dispatchPostSyncEvents,
    notifySyncConnectStatus,
    notifySyncStatusUpdated,
    showTransientSyncToast,
} from '../../utils/syncEvents';
import { tourBridge } from '../../utils/tourBridge';
import type { SecurityLockdownDetails, SecurityLockdownKind } from './types';

interface SecurityLockdownEventPayload {
    reason: 'handover' | 'clone' | 'fork';
    targetEpoch?: number;
    isSeedRecovery?: boolean;
    mirrorUrl?: string;
    folderName?: string;
}

interface UseSessionEventBridgeParams {
    isAuthenticated: boolean;
    isAuthenticatedRef: MutableRefObject<boolean>;
    hasCachedSessionRef: MutableRefObject<boolean>;
    sessionGenRef: MutableRefObject<number>;
    setIsAuthenticated: Dispatch<SetStateAction<boolean>>;
    setHasCachedSession: Dispatch<SetStateAction<boolean>>;
    setIsForkLocked: Dispatch<SetStateAction<boolean>>;
    setLockdownKind: Dispatch<SetStateAction<SecurityLockdownKind>>;
    setIsRecoveryRequired: Dispatch<SetStateAction<boolean>>;
    setProfileName: Dispatch<SetStateAction<string>>;
    setDisplayProfileName: Dispatch<SetStateAction<string>>;
    setUserAvatarUrl: Dispatch<SetStateAction<string | null>>;
    triggerSecurityLockdown: (kind: SecurityLockdownKind, details?: SecurityLockdownDetails) => void;
}

export function useSessionEventBridge({
    isAuthenticated,
    isAuthenticatedRef,
    hasCachedSessionRef,
    sessionGenRef,
    setIsAuthenticated,
    setHasCachedSession,
    setIsForkLocked,
    setLockdownKind,
    setIsRecoveryRequired,
    setProfileName,
    setDisplayProfileName,
    setUserAvatarUrl,
    triggerSecurityLockdown,
}: UseSessionEventBridgeParams) {
    const { t } = useTranslation();
    const lastNotifiedJobRef = useRef<string>('');
    const pendingRecheckInFlightRef = useRef(false);
    const lastPendingRecheckAtRef = useRef(0);

    const triggerPendingAuthRecheck = useCallback(() => {
        if (!isAuthenticatedRef.current) return;
        if (typeof marketService?.recheckPendingPublicSyncs !== 'function') return;
        const now = Date.now();
        if (pendingRecheckInFlightRef.current || now - lastPendingRecheckAtRef.current < 10_000) {
            return;
        }
        const gen = sessionGenRef.current;
        pendingRecheckInFlightRef.current = true;
        lastPendingRecheckAtRef.current = now;
        Promise.resolve(marketService.recheckPendingPublicSyncs())
            .then((activated) => {
                if (!isAuthenticatedRef.current || sessionGenRef.current !== gen) {
                    return;
                }
                if (Array.isArray(activated) && activated.length > 0) {
                    notifySyncStatusUpdated();
                    for (const item of activated) {
                        const host = formatSyncHostLabel(item.writeUrl) || item.writeUrl;
                        showTransientSyncToast({
                            message: t('settings.syncPendingActivatedToast', { host }),
                            variant: 'success',
                        });
                    }
                }
            })
            .catch(() => {
                // Silent best-effort foreground check
            })
            .finally(() => {
                pendingRecheckInFlightRef.current = false;
            });
    }, [isAuthenticatedRef, sessionGenRef, t]);

    const syncNetworkStatusNow = useCallback(() => {
        if (typeof navigator === 'undefined') return;
        const isOnline = navigator.onLine !== false;
        const isWifi = detectIsWifiConnection();
        const isVisible =
            typeof document === 'undefined' ? true : document.visibilityState !== 'hidden';
        void updateNetworkStatus(isOnline, isWifi, isVisible);
    }, []);

    // Lightweight network & visibility bridge feeding the backend BackgroundSyncCoordinator.
    useEffect(() => {
        if (typeof window === 'undefined') return;
        syncNetworkStatusNow();
        const handleStateChange = () => {
            syncNetworkStatusNow();
            if (typeof document === 'undefined' || document.visibilityState !== 'hidden') {
                triggerPendingAuthRecheck();
            }
        };
        const handleWindowFocus = () => {
            triggerPendingAuthRecheck();
        };
        window.addEventListener('online', handleStateChange);
        window.addEventListener('offline', handleStateChange);
        window.addEventListener('focus', handleWindowFocus);
        if (typeof document !== 'undefined') {
            document.addEventListener('visibilitychange', handleStateChange);
        }
        const navConn = (navigator as Navigator & {
            connection?: {
                addEventListener?: (t: string, cb: () => void) => void;
                removeEventListener?: (t: string, cb: () => void) => void;
            };
        }).connection;
        navConn?.addEventListener?.('change', handleStateChange);

        return () => {
            window.removeEventListener('online', handleStateChange);
            window.removeEventListener('offline', handleStateChange);
            window.removeEventListener('focus', handleWindowFocus);
            if (typeof document !== 'undefined') {
                document.removeEventListener('visibilitychange', handleStateChange);
            }
            navConn?.removeEventListener?.('change', handleStateChange);
        };
    }, [syncNetworkStatusNow, triggerPendingAuthRecheck]);

    useEffect(() => {
        if (!isAuthenticated) {
            lastNotifiedJobRef.current = '';
            lastPendingRecheckAtRef.current = 0;
            return;
        }
        const gen = sessionGenRef.current;
        if (typeof marketService?.getSyncConnectStatus === 'function') {
            Promise.resolve(marketService.getSyncConnectStatus())
                .then((st) => {
                    if (st && isAuthenticatedRef.current && sessionGenRef.current === gen) {
                        notifySyncConnectStatus(st);
                    }
                })
                .catch(() => {});
        }
    }, [isAuthenticated, isAuthenticatedRef, sessionGenRef]);

    // Subscribe to backend coordinator events so UI components refresh immediately.
    useEffect(() => {
        if (typeof window === 'undefined') return;
        let cancelled = false;
        const unlisteners: Array<() => void> = [];

        const setup = async () => {
            const register = async <T,>(
                event: string,
                handler: (payload: T) => void,
            ): Promise<void> => {
                try {
                    const unlisten = await Promise.resolve(
                        listen<T>(event, (ev) => {
                            if (!cancelled) {
                                handler(ev.payload);
                            }
                        }),
                    );
                    if (typeof unlisten === 'function') {
                        if (cancelled) {
                            unlisten();
                        } else {
                            unlisteners.push(unlisten);
                        }
                    }
                } catch {
                    // Ignore in non-Tauri / unit-test environments without event bridge
                }
            };

            await Promise.all([
                register<FrontendAutoBackupStatusDto | null>(
                    'humoco://backup-updated',
                    (status) => {
                        dispatchBackupUpdated(status ?? undefined);
                    },
                ),
                register<FrontendBackupSyncResult | null>(
                    'humoco://sync-status-updated',
                    (res) => {
                        notifySyncStatusUpdated();
                        if (res) {
                            const retrySecs = rateLimitManager.extractRetryAfter(res);
                            if (retrySecs) rateLimitManager.setCooldown(retrySecs);
                        }
                    },
                ),
                register<FrontendPostSyncResult | null>(
                    'humoco://post-synced',
                    (res) => {
                        if (!res) return;
                        const retrySecs = rateLimitManager.extractRetryAfter(res);
                        if (retrySecs) rateLimitManager.setCooldown(retrySecs);
                        dispatchPostSyncEvents(res);
                    },
                ),
                register<FrontendMarketSyncResult | null>(
                    'humoco://market-synced',
                    (res) => {
                        if (res) {
                            const retrySecs = rateLimitManager.extractRetryAfter(res);
                            if (retrySecs) rateLimitManager.setCooldown(retrySecs);
                        }
                        dispatchMarketSyncEvents(res);
                    },
                ),
                register<unknown>('humoco://conflicts-updated', () => {
                    emitAppEvent(APP_EVENTS.CONFLICTS_UPDATED);
                }),
                register<FrontendSyncConnectStatus | null>(
                    'humoco://sync-connect-progress',
                    (status) => {
                        if (!status) return;
                        notifySyncConnectStatus(status);
                        const terminalKey = `${status.jobId}:${status.phase}`;
                        if (
                            (status.phase === 'succeeded' || status.phase === 'failed') &&
                            lastNotifiedJobRef.current !== terminalKey
                        ) {
                            lastNotifiedJobRef.current = terminalKey;
                            const host = status.serverHost || '';
                            if (status.phase === 'succeeded') {
                                notifySyncStatusUpdated();
                                showTransientSyncToast({
                                    message: t('settings.syncConnectBgSuccess', { host }),
                                    variant: 'success',
                                });
                            } else {
                                const isDailyRegLimit =
                                    status.errorCode === 'error.sync.dailyRegistrationLimit';
                                const hasEmailFallback = Boolean(
                                    !isDailyRegLimit &&
                                        status.registerUrl &&
                                        status.registrationGates?.includes('email'),
                                );
                                showTransientSyncToast({
                                    message: t('settings.syncConnectBgFailedTitle', { host }),
                                    subtitle: hasEmailFallback
                                        ? t('settings.syncConnectBgFailedTryEmail')
                                        : status.errorCode || status.errorMessage
                                          ? translateError(
                                                {
                                                    code: status.errorCode ?? undefined,
                                                    message: status.errorMessage ?? '',
                                                },
                                                t,
                                            )
                                          : undefined,
                                    variant: 'error',
                                    target: { view: 'settings', initialSection: 'sync' },
                                });
                            }
                        }
                    },
                ),
                register<SecurityLockdownEventPayload | null>(
                    'humoco://security-lockdown',
                    (payload) => {
                        if (
                            !payload ||
                            (payload.reason !== 'handover' &&
                                payload.reason !== 'clone' &&
                                payload.reason !== 'fork')
                        ) {
                            return;
                        }
                        hasCachedSessionRef.current = false;
                        setHasCachedSession(false);
                        emitAppEvent(APP_EVENTS.SESSION_LOCKED);
                        triggerSecurityLockdown(payload.reason, {
                            targetEpoch: payload.targetEpoch,
                            isSeedRecovery: payload.isSeedRecovery,
                            folderName: payload.folderName,
                        });
                    },
                ),
            ]);
        };

        void setup();
        return () => {
            cancelled = true;
            for (const unlisten of unlisteners) {
                unlisten();
            }
        };
    }, [hasCachedSessionRef, setHasCachedSession, triggerSecurityLockdown, t]);

    useEffect(() => {
        let active = true;
        const expectedGen = sessionGenRef.current;

        const applySummary = (mp: FrontendMyMarketProfile | undefined | null) => {
            if (!mp?.profile) return;
            const fullName = [mp.profile.firstName, mp.profile.lastName]
                .map((s) => s?.trim())
                .filter(Boolean)
                .join(' ');
            setDisplayProfileName(fullName || mp.profile.organization?.trim() || '');
            setUserAvatarUrl(mp.profile.pictureUrl?.trim() || null);
        };

        const loadSummary = () => {
            if (!isAuthenticated) return;
            if (typeof marketService?.getMyMarketProfile !== 'function') return;
            Promise.resolve(marketService.getMyMarketProfile())
                .then((mp) => {
                    if (!active || sessionGenRef.current !== expectedGen || !isAuthenticatedRef.current) return;
                    applySummary(mp);
                })
                .catch(() => {});
        };

        loadSummary();

        const onProfileUpdated = (e: Event) => {
            const custom = e as CustomEvent<FrontendMyMarketProfile | undefined>;
            if (custom.detail?.profile) {
                applySummary(custom.detail);
            } else {
                loadSummary();
            }
        };

        window.addEventListener(MY_PROFILE_UPDATED_EVENT, onProfileUpdated);
        return () => {
            active = false;
            window.removeEventListener(MY_PROFILE_UPDATED_EVENT, onProfileUpdated);
        };
    }, [isAuthenticated, isAuthenticatedRef, sessionGenRef, setDisplayProfileName, setUserAvatarUrl]);

    useEffect(() => {
        return tourBridge.subscribe((partial) => {
            if (partial.isAuthenticated !== undefined) {
                setIsAuthenticated(partial.isAuthenticated);
                isAuthenticatedRef.current = partial.isAuthenticated;
            }
            if (partial.hasCachedSession !== undefined) {
                setHasCachedSession(partial.hasCachedSession);
                hasCachedSessionRef.current = partial.hasCachedSession;
            }
            if (partial.isForkLocked !== undefined) {
                setIsForkLocked(partial.isForkLocked);
                setLockdownKind(partial.isForkLocked ? 'fork' : null);
            }
            if (partial.isRecoveryRequired !== undefined) {
                setIsRecoveryRequired(partial.isRecoveryRequired);
            }
            if (partial.profileName !== undefined) {
                setProfileName(partial.profileName);
            }
        });
    }, [
        hasCachedSessionRef,
        isAuthenticatedRef,
        setHasCachedSession,
        setIsAuthenticated,
        setIsForkLocked,
        setIsRecoveryRequired,
        setLockdownKind,
        setProfileName,
    ]);

    return { syncNetworkStatusNow };
}
