// src/hooks/useSessionHeartbeat.ts
import { useEffect, useRef } from 'react';
import { authService, SessionStatusDto } from '../services/authService';
import { logger } from '../utils/log';
import { stringifyError } from '../utils/errorHelper';
import {
    clearPendingHideSuppression,
    consumeHideSuppression,
    markFileInputPickerOpening,
} from '../utils/backgroundLogoutGuard';

export interface SessionHeartbeatOptions {
    isAuthenticated: boolean;
    hasCachedSession: boolean;
    autoLogoutSeconds: number | null;
    autoLogoutOnHide: boolean;
    isEmergencyLockdown?: boolean;
    onStatusSync: (status: SessionStatusDto) => void;
    onAutoLogout: (reason: 'inactivity' | 'background') => void;
    lastHeartbeatRef: React.MutableRefObject<number>;
    getSessionGen?: () => number;
}

export function useSessionHeartbeat({
    isAuthenticated,
    hasCachedSession,
    autoLogoutSeconds,
    autoLogoutOnHide,
    isEmergencyLockdown = false,
    onStatusSync,
    onAutoLogout,
    lastHeartbeatRef,
    getSessionGen,
}: SessionHeartbeatOptions) {
    const isAuthenticatedRef = useRef(isAuthenticated);
    const hasCachedSessionRef = useRef(hasCachedSession);
    const autoLogoutSecondsRef = useRef(autoLogoutSeconds);
    const autoLogoutOnHideRef = useRef(autoLogoutOnHide);
    const isEmergencyLockdownRef = useRef(isEmergencyLockdown);
    const getSessionGenRef = useRef(getSessionGen);
    const onAutoLogoutRef = useRef(onAutoLogout);
    const lastActivityAtRef = useRef(Date.now());

    isAuthenticatedRef.current = isAuthenticated;
    hasCachedSessionRef.current = hasCachedSession;
    autoLogoutSecondsRef.current = autoLogoutSeconds;
    autoLogoutOnHideRef.current = autoLogoutOnHide;
    isEmergencyLockdownRef.current = isEmergencyLockdown;
    getSessionGenRef.current = getSessionGen;
    onAutoLogoutRef.current = onAutoLogout;

    // Reset local activity clock whenever a session begins
    useEffect(() => {
        if (isAuthenticated) {
            lastActivityAtRef.current = Date.now();
        }
    }, [isAuthenticated]);

    // Global Activity Listener + capture-phase file-input guard
    useEffect(() => {
        const handleActivity = () => {
            if (!isAuthenticatedRef.current) return;
            const now = Date.now();
            const limitSecs = autoLogoutSecondsRef.current;
            if (
                typeof limitSecs === 'number' &&
                limitSecs > 0 &&
                now - lastActivityAtRef.current >= limitSecs * 1000
            ) {
                logger.info('Activity detected after elapsed inactivity timeout: logging out.');
                onAutoLogoutRef.current('inactivity');
                return;
            }
            lastActivityAtRef.current = now;
            if (now < lastHeartbeatRef.current || now - lastHeartbeatRef.current > 2000) {
                lastHeartbeatRef.current = now;
                const expectedGen = getSessionGenRef.current?.();
                authService
                    .refreshSessionActivity()
                    .then((stillActive) => {
                        if (
                            stillActive === false &&
                            isAuthenticatedRef.current &&
                            (expectedGen === undefined ||
                                getSessionGenRef.current?.() === expectedGen)
                        ) {
                            logger.info('Session activity refresh rejected: auto-logout triggered.');
                            onAutoLogoutRef.current('inactivity');
                        }
                    })
                    .catch((e) =>
                        logger.warn(`Heartbeat failed: ${stringifyError(e)}`),
                    );
            }
        };

        const handleFileInputClick = (e: Event) => {
            if (!isAuthenticatedRef.current) return;
            const target = e.target;
            if (target instanceof HTMLInputElement && target.type === 'file') {
                markFileInputPickerOpening();
            }
        };

        window.addEventListener('mousemove', handleActivity);
        window.addEventListener('keydown', handleActivity);
        window.addEventListener('click', handleActivity);
        window.addEventListener('touchstart', handleActivity, { passive: true });
        window.addEventListener('pointerdown', handleActivity, { passive: true });
        document.addEventListener('click', handleFileInputClick, true);

        return () => {
            window.removeEventListener('mousemove', handleActivity);
            window.removeEventListener('keydown', handleActivity);
            window.removeEventListener('click', handleActivity);
            window.removeEventListener('touchstart', handleActivity);
            window.removeEventListener('pointerdown', handleActivity);
            document.removeEventListener('click', handleFileInputClick, true);
        };
    }, [lastHeartbeatRef]);

    // Polling for Session Status + immediate refresh/auto-logout on background/foreground transitions
    useEffect(() => {
        const checkStatus = async () => {
            if (!isAuthenticatedRef.current) return;
            const expectedGen = getSessionGenRef.current?.();
            try {
                const status = await authService.getSessionStatus();
                if (
                    !isAuthenticatedRef.current ||
                    (expectedGen !== undefined &&
                        getSessionGenRef.current?.() !== expectedGen)
                ) {
                    return;
                }
                if (!status.isUnlocked) {
                    logger.info('Session background check: Auto-logout detected.');
                    onAutoLogoutRef.current('inactivity');
                    return;
                }
                if (hasCachedSessionRef.current && !status.hasCachedSession) {
                    logger.info('Session background check: Session expired.');
                    onStatusSync(status);
                }
            } catch (e) {
                logger.error(`Session check failed: ${stringifyError(e)}`);
            }
        };

        const handleVisibilityChange = () => {
            if (!isAuthenticatedRef.current) return;

            if (document.visibilityState === 'hidden') {
                if (
                    autoLogoutOnHideRef.current &&
                    !isEmergencyLockdownRef.current &&
                    !consumeHideSuppression()
                ) {
                    logger.info('App hidden with autoLogoutOnHide enabled: logging out.');
                    onAutoLogoutRef.current('background');
                }
                return;
            }

            if (document.visibilityState === 'visible') {
                clearPendingHideSuppression();
                const limitSecs = autoLogoutSecondsRef.current;
                if (
                    typeof limitSecs === 'number' &&
                    limitSecs > 0 &&
                    Date.now() - lastActivityAtRef.current >= limitSecs * 1000
                ) {
                    logger.info('Foreground resume detected elapsed inactivity timeout: logging out.');
                    onAutoLogoutRef.current('inactivity');
                    return;
                }
                void checkStatus();
            }
        };

        const interval = setInterval(checkStatus, 10000);
        document.addEventListener('visibilitychange', handleVisibilityChange);
        return () => {
            clearInterval(interval);
            document.removeEventListener('visibilitychange', handleVisibilityChange);
        };
    }, [onStatusSync]);
}
