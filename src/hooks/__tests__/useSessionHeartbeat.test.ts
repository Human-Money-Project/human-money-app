import { renderHook, act } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { useSessionHeartbeat } from '../useSessionHeartbeat';
import { authService, type SessionStatusDto } from '../../services/authService';
import {
    resetBackgroundLogoutGuardForTest,
    withBackgroundLogoutSuppressed,
} from '../../utils/backgroundLogoutGuard';

vi.mock('../../services/authService', () => ({
    authService: {
        refreshSessionActivity: vi.fn().mockResolvedValue(true),
        getSessionStatus: vi.fn(),
    },
}));

describe('useSessionHeartbeat', () => {
    const originalVisibilityDescriptor = Object.getOwnPropertyDescriptor(document, 'visibilityState');

    const setVisibilityState = (state: DocumentVisibilityState) => {
        Object.defineProperty(document, 'visibilityState', {
            configurable: true,
            get: () => state,
        });
    };

    beforeEach(() => {
        vi.clearAllMocks();
        resetBackgroundLogoutGuardForTest();
        vi.mocked(authService.refreshSessionActivity).mockResolvedValue(true);
        vi.useFakeTimers();
        vi.setSystemTime(new Date(10_000));
    });

    afterEach(() => {
        resetBackgroundLogoutGuardForTest();
        vi.useRealTimers();
        if (originalVisibilityDescriptor) {
            Object.defineProperty(document, 'visibilityState', originalVisibilityDescriptor);
        } else {
            delete (document as { visibilityState?: DocumentVisibilityState }).visibilityState;
        }
    });

    it('refreshes session activity on mobile touchstart and pointerdown even when hasCachedSession is false (timeout=0)', () => {
        const lastHeartbeatRef = { current: 0 };
        const onStatusSync = vi.fn();
        const onAutoLogout = vi.fn();

        const { unmount } = renderHook(() =>
            useSessionHeartbeat({
                isAuthenticated: true,
                hasCachedSession: false,
                autoLogoutSeconds: 900,
                autoLogoutOnHide: false,
                onStatusSync,
                onAutoLogout,
                lastHeartbeatRef,
            }),
        );

        act(() => {
            window.dispatchEvent(new Event('touchstart'));
        });
        expect(authService.refreshSessionActivity).toHaveBeenCalledTimes(1);

        // Within 2s throttle window -> ignored
        act(() => {
            vi.advanceTimersByTime(1000);
            window.dispatchEvent(new Event('pointerdown'));
        });
        expect(authService.refreshSessionActivity).toHaveBeenCalledTimes(1);

        // Past 2s throttle window -> pointerdown triggers refresh
        act(() => {
            vi.advanceTimersByTime(1500);
            window.dispatchEvent(new Event('pointerdown'));
        });
        expect(authService.refreshSessionActivity).toHaveBeenCalledTimes(2);
        expect(onAutoLogout).not.toHaveBeenCalled();

        unmount();
        act(() => {
            vi.advanceTimersByTime(5000);
            window.dispatchEvent(new Event('touchstart'));
        });
        expect(authService.refreshSessionActivity).toHaveBeenCalledTimes(2);
    });

    it('triggers immediate inactivity auto-logout when refreshSessionActivity returns false', async () => {
        vi.mocked(authService.refreshSessionActivity).mockResolvedValueOnce(false);
        const lastHeartbeatRef = { current: 0 };
        const onStatusSync = vi.fn();
        const onAutoLogout = vi.fn();

        renderHook(() =>
            useSessionHeartbeat({
                isAuthenticated: true,
                hasCachedSession: true,
                autoLogoutSeconds: 900,
                autoLogoutOnHide: false,
                onStatusSync,
                onAutoLogout,
                lastHeartbeatRef,
            }),
        );

        await act(async () => {
            window.dispatchEvent(new Event('mousemove'));
            await Promise.resolve();
        });

        expect(authService.refreshSessionActivity).toHaveBeenCalledTimes(1);
        expect(onAutoLogout).toHaveBeenCalledTimes(1);
        expect(onAutoLogout).toHaveBeenCalledWith('inactivity');
    });

    it('syncs lock state on foreground resume when password cache expired while unlocked, and auto-logs out when locked', async () => {
        const cacheExpiredStatus: SessionStatusDto = {
            isUnlocked: true,
            hasCachedSession: false,
            accessMode: 'full',
            baseAccessMode: 'full',
        };
        const lockedStatus: SessionStatusDto = {
            isUnlocked: false,
            hasCachedSession: false,
            accessMode: 'locked',
            baseAccessMode: 'locked',
        };
        vi.mocked(authService.getSessionStatus)
            .mockResolvedValueOnce(cacheExpiredStatus)
            .mockResolvedValueOnce(lockedStatus);

        const lastHeartbeatRef = { current: 0 };
        const onStatusSync = vi.fn();
        const onAutoLogout = vi.fn();

        renderHook(() =>
            useSessionHeartbeat({
                isAuthenticated: true,
                hasCachedSession: true,
                autoLogoutSeconds: 0,
                autoLogoutOnHide: false,
                onStatusSync,
                onAutoLogout,
                lastHeartbeatRef,
            }),
        );

        // Returning to hidden state without autoLogoutOnHide must not poll or logout
        setVisibilityState('hidden');
        await act(async () => {
            document.dispatchEvent(new Event('visibilitychange'));
        });
        expect(authService.getSessionStatus).not.toHaveBeenCalled();
        expect(onAutoLogout).not.toHaveBeenCalled();

        // Resuming to visible state triggers immediate session check and syncs cache expiry
        setVisibilityState('visible');
        await act(async () => {
            document.dispatchEvent(new Event('visibilitychange'));
        });
        expect(authService.getSessionStatus).toHaveBeenCalledTimes(1);
        expect(onStatusSync).toHaveBeenCalledTimes(1);
        expect(onStatusSync).toHaveBeenCalledWith(cacheExpiredStatus);
        expect(onAutoLogout).not.toHaveBeenCalled();

        // Next poll sees isUnlocked: false -> triggers auto-logout
        await act(async () => {
            vi.advanceTimersByTime(10_000);
        });
        expect(onAutoLogout).toHaveBeenCalledTimes(1);
        expect(onAutoLogout).toHaveBeenCalledWith('inactivity');
    });

    it('immediately logs out on hide when autoLogoutOnHide is true, except during suppressed pickers or emergency lockdown', async () => {
        const lastHeartbeatRef = { current: 0 };
        const onStatusSync = vi.fn();
        const onAutoLogout = vi.fn();

        const { rerender } = renderHook(
            (props: { lockdown: boolean }) =>
                useSessionHeartbeat({
                    isAuthenticated: true,
                    hasCachedSession: true,
                    autoLogoutSeconds: 900,
                    autoLogoutOnHide: true,
                    isEmergencyLockdown: props.lockdown,
                    onStatusSync,
                    onAutoLogout,
                    lastHeartbeatRef,
                }),
            { initialProps: { lockdown: true } },
        );

        // 1. Emergency lockdown suppresses background auto-logout
        setVisibilityState('hidden');
        act(() => {
            document.dispatchEvent(new Event('visibilitychange'));
        });
        expect(onAutoLogout).not.toHaveBeenCalled();

        setVisibilityState('visible');
        act(() => {
            document.dispatchEvent(new Event('visibilitychange'));
        });
        rerender({ lockdown: false });

        // 2. Native file/camera dialog wrapper suppresses hide logout
        await withBackgroundLogoutSuppressed(async () => {
            setVisibilityState('hidden');
            act(() => {
                document.dispatchEvent(new Event('visibilitychange'));
            });
        });
        expect(onAutoLogout).not.toHaveBeenCalled();

        setVisibilityState('visible');
        act(() => {
            document.dispatchEvent(new Event('visibilitychange'));
        });

        // 3. Clicking an <input type="file"> suppresses the immediate hide transition
        const fileInput = document.createElement('input');
        fileInput.type = 'file';
        document.body.appendChild(fileInput);
        try {
            act(() => {
                fileInput.dispatchEvent(new MouseEvent('click', { bubbles: true }));
            });
            setVisibilityState('hidden');
            act(() => {
                document.dispatchEvent(new Event('visibilitychange'));
            });
            expect(onAutoLogout).not.toHaveBeenCalled();
        } finally {
            fileInput.remove();
        }

        setVisibilityState('visible');
        act(() => {
            document.dispatchEvent(new Event('visibilitychange'));
        });

        // 4. Normal app hide triggers immediate background auto-logout
        setVisibilityState('hidden');
        act(() => {
            document.dispatchEvent(new Event('visibilitychange'));
        });
        expect(onAutoLogout).toHaveBeenCalledTimes(1);
        expect(onAutoLogout).toHaveBeenCalledWith('background');
    });

    it('immediately logs out on foreground resume when local inactivity duration elapsed (anti-flash)', () => {
        const lastHeartbeatRef = { current: 0 };
        const onStatusSync = vi.fn();
        const onAutoLogout = vi.fn();

        renderHook(() =>
            useSessionHeartbeat({
                isAuthenticated: true,
                hasCachedSession: true,
                autoLogoutSeconds: 300,
                autoLogoutOnHide: false,
                onStatusSync,
                onAutoLogout,
                lastHeartbeatRef,
            }),
        );

        setVisibilityState('hidden');
        act(() => {
            document.dispatchEvent(new Event('visibilitychange'));
        });

        // Simulate 5 minutes passing while suspended/backgrounded
        act(() => {
            vi.setSystemTime(new Date(10_000 + 300_000));
        });

        setVisibilityState('visible');
        act(() => {
            document.dispatchEvent(new Event('visibilitychange'));
        });

        expect(onAutoLogout).toHaveBeenCalledTimes(1);
        expect(onAutoLogout).toHaveBeenCalledWith('inactivity');
        expect(authService.getSessionStatus).not.toHaveBeenCalled();
    });

    it('expires file-input hide suppression after 3s on desktop so later minimizes still trigger autoLogoutOnHide', () => {
        const lastHeartbeatRef = { current: 0 };
        const onStatusSync = vi.fn();
        const onAutoLogout = vi.fn();

        renderHook(() =>
            useSessionHeartbeat({
                isAuthenticated: true,
                hasCachedSession: true,
                autoLogoutSeconds: 900,
                autoLogoutOnHide: true,
                onStatusSync,
                onAutoLogout,
                lastHeartbeatRef,
            }),
        );

        const fileInput = document.createElement('input');
        fileInput.type = 'file';
        document.body.appendChild(fileInput);
        try {
            act(() => {
                fileInput.dispatchEvent(new MouseEvent('click', { bubbles: true }));
            });
        } finally {
            fileInput.remove();
        }

        // Desktop modal picker never transitioned visibilityState to hidden.
        // After >3s, minimizing the window must still enforce autoLogoutOnHide.
        act(() => {
            vi.advanceTimersByTime(3500);
        });
        setVisibilityState('hidden');
        act(() => {
            document.dispatchEvent(new Event('visibilitychange'));
        });

        expect(onAutoLogout).toHaveBeenCalledTimes(1);
        expect(onAutoLogout).toHaveBeenCalledWith('background');
    });

    it('does not freeze activity heartbeats after a backward clock jump and detects elapsed inactivity on mousemove', () => {
        const lastHeartbeatRef = { current: 0 };
        const onStatusSync = vi.fn();
        const onAutoLogout = vi.fn();

        renderHook(() =>
            useSessionHeartbeat({
                isAuthenticated: true,
                hasCachedSession: true,
                autoLogoutSeconds: 300,
                autoLogoutOnHide: false,
                onStatusSync,
                onAutoLogout,
                lastHeartbeatRef,
            }),
        );

        act(() => {
            window.dispatchEvent(new Event('click'));
        });
        expect(authService.refreshSessionActivity).toHaveBeenCalledTimes(1);

        // Simulate backward system clock jump of 60s -> activity must still trigger heartbeat
        act(() => {
            vi.setSystemTime(new Date(10_000 - 60_000));
            window.dispatchEvent(new Event('click'));
        });
        expect(authService.refreshSessionActivity).toHaveBeenCalledTimes(2);
        expect(onAutoLogout).not.toHaveBeenCalled();

        // Advance past 300s from original start and fire mousemove -> immediate inactivity logout
        act(() => {
            vi.setSystemTime(new Date(10_000 + 300_000));
            window.dispatchEvent(new Event('mousemove'));
        });
        expect(onAutoLogout).toHaveBeenCalledTimes(1);
        expect(onAutoLogout).toHaveBeenCalledWith('inactivity');
    });

    it('suppresses activity-rejection and status-poll auto-logout while emergency lockdown is active', async () => {
        const lockedStatus: SessionStatusDto = {
            isUnlocked: false,
            hasCachedSession: false,
            accessMode: 'locked',
            baseAccessMode: 'locked',
        };
        vi.mocked(authService.refreshSessionActivity).mockResolvedValue(false);
        vi.mocked(authService.getSessionStatus).mockResolvedValue(lockedStatus);

        const lastHeartbeatRef = { current: 0 };
        const onStatusSync = vi.fn();
        const onAutoLogout = vi.fn();
        const emergencyLockdownRef = { current: true };

        renderHook(() =>
            useSessionHeartbeat({
                isAuthenticated: true,
                hasCachedSession: true,
                autoLogoutSeconds: 900,
                autoLogoutOnHide: true,
                isEmergencyLockdown: false,
                isEmergencyLockdownRef: emergencyLockdownRef,
                onStatusSync,
                onAutoLogout,
                lastHeartbeatRef,
            }),
        );

        await act(async () => {
            window.dispatchEvent(new Event('click'));
            vi.advanceTimersByTime(10_000);
            await Promise.resolve();
        });
        expect(onAutoLogout).not.toHaveBeenCalled();

        // Positive baseline: once lockdown clears, the same locked status triggers auto-logout
        emergencyLockdownRef.current = false;
        await act(async () => {
            vi.advanceTimersByTime(10_000);
            await Promise.resolve();
        });
        expect(onAutoLogout).toHaveBeenCalledTimes(1);
        expect(onAutoLogout).toHaveBeenCalledWith('inactivity');
    });
});
