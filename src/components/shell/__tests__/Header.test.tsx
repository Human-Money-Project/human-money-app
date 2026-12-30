import { render, screen, act, fireEvent, waitFor } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { Header, resolveHeaderTitleKey } from '../Header';
import {
    notifySyncStatusUpdated,
    openQuickContactModal,
} from '../../../utils/syncEvents';
import { setOfflineStartChosen } from '../../../utils/setupChecklist';
import type { FrontendSyncOverviewStatus } from '../../../types';

let mockView = 'logged_in';
let mockFolderName = 'profile-alice';
let mockProfileName = 'Alice';
let mockContactsState: { contacts: unknown[]; isLoading: boolean; hasLoaded: boolean } = {
    contacts: [{ did: 'did:key:zExisting' }],
    isLoading: false,
    hasLoaded: true,
};
const mockQuickModalRender = vi.fn();
const mockGetSyncOverviewStatus = vi.fn<() => Promise<Partial<FrontendSyncOverviewStatus>>>();

vi.mock('../../../services/marketService', () => ({
    marketService: {
        getSyncOverviewStatus: () => mockGetSyncOverviewStatus(),
    },
}));

vi.mock('../../../context/NavigationContext', () => ({
    useNavigation: () => ({
        appState: { view: mockView },
        navigate: vi.fn(),
        setSidebarOpen: vi.fn(),
    }),
}));

vi.mock('../../../context/SessionContext', () => ({
    useSession: () => ({
        isAuthenticated: true,
        folderName: mockFolderName,
        profileName: mockProfileName,
    }),
}));

vi.mock('../../../hooks/useContactResolver', () => ({
    useContactResolver: () => mockContactsState,
}));

vi.mock('../NotificationBell', () => ({
    NotificationBell: () => <div data-testid="mock-notification-bell" />,
}));

vi.mock('../StatusChip', () => ({
    StatusChip: () => <div data-testid="mock-status-chip" />,
}));

vi.mock('../../profile/QuickContactModal', () => ({
    QuickContactModal: (props: { isOpen: boolean; initialMode?: string }) => {
        mockQuickModalRender(props);
        return props.isOpen ? <div data-testid="mock-quick-contact-modal" data-mode={props.initialMode} /> : null;
    },
}));

vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: (key: string) => key,
    }),
}));

describe('Header Component', () => {
    beforeEach(() => {
        localStorage.clear();
        mockView = 'logged_in';
        mockFolderName = 'profile-alice';
        mockProfileName = 'Alice';
        mockContactsState = {
            contacts: [{ did: 'did:key:zExisting' }],
            isLoading: false,
            hasLoaded: true,
        };
        mockGetSyncOverviewStatus.mockReset();
        mockGetSyncOverviewStatus.mockResolvedValue({ connectedCount: 0 });
    });

    it('renders localized messages title instead of appName fallback for messages view', () => {
        mockView = 'messages';
        render(<Header />);

        const heading = screen.getByRole('heading', { level: 1 });
        expect(heading).toHaveTextContent('sidebar.messages');
        expect(heading).not.toHaveTextContent('common.appName');
    });

    it('uses concise section titles on fullscreen status views instead of duplicating hero headings', () => {
        const basePayload = {
            senderId: 'did:key:zSender',
            transferSummary: { summableAmounts: { Taler: '10' }, countableItems: {} },
            involvedVouchers: ['v1'],
        };
        const pendingTitle = resolveHeaderTitleKey({
            view: 'receive_success',
            payload: { ...basePayload, newlyCommitted: false },
        });
        expect(pendingTitle).toBe('transfer.receive');
        expect(pendingTitle).not.toBe('transfer.receiveSuccess.transferComplete');

        const conflictTitle = resolveHeaderTitleKey({
            view: 'receive_success',
            payload: { ...basePayload, isReplay: true, verifiableConflicts: { v1: [] } },
        });
        expect(conflictTitle).toBe('transfer.receive');
        expect(conflictTitle).not.toBe('transfer.receiveSuccess.securityWarning');

        const sendSuccessTitle = resolveHeaderTitleKey({
            view: 'transfer_success',
            recipientId: 'did:key:zRecip',
            summary: '10 Taler',
            bundleData: [1],
        });
        expect(sendSuccessTitle).toBe('transfer.send');
        expect(sendSuccessTitle).not.toBe('transfer.success.title');
    });

    it('wraps and constrains header title on narrow mobile screens so long titles do not clip into action buttons', () => {
        mockView = 'transaction_history';
        render(<Header />);

        const heading = screen.getByRole('heading', { level: 1 });
        expect(heading).toHaveClass('min-w-0', 'break-words');
        expect(heading.parentElement).toHaveClass('min-w-0', 'flex-1');
    });

    it('opens QuickContactModal on openQuickContactModal event and highlights share button', () => {
        mockQuickModalRender.mockClear();
        mockView = 'logged_in';
        render(<Header />);

        const shareBtn = screen.getByTestId('header-paste-link-btn');
        expect(shareBtn).toHaveClass('bg-theme-primary/10', 'text-theme-primary');
        expect(screen.queryByTestId('mock-quick-contact-modal')).not.toBeInTheDocument();

        act(() => {
            openQuickContactModal('share');
        });

        const modal = screen.getByTestId('mock-quick-contact-modal');
        expect(modal).toBeInTheDocument();
        expect(modal).toHaveAttribute('data-mode', 'share');
    });

    it('waits until sync is connected or offline start is chosen, pulses while hint is visible, and persists dismissal per profile', async () => {
        mockView = 'logged_in';
        mockContactsState = { contacts: [], isLoading: false, hasLoaded: true };
        mockGetSyncOverviewStatus.mockResolvedValue({ connectedCount: 0 });

        const { unmount } = render(<Header />);
        const shareBtn = screen.getByTestId('header-paste-link-btn');
        // No sync & no offline choice -> hint must NOT compete with Phase 1 sync step
        await waitFor(() => {
            expect(mockGetSyncOverviewStatus).toHaveBeenCalledTimes(1);
        });
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        expect(shareBtn).not.toHaveClass('animate-pulse');

        // Choosing offline start live in the same tab immediately shows hint + pulse
        act(() => {
            setOfflineStartChosen('profile-alice', true);
        });
        expect(screen.getByTestId('header-share-onboarding-hint')).toBeInTheDocument();
        expect(shareBtn).toHaveClass('bg-theme-primary', 'text-white', 'animate-pulse', 'motion-reduce:animate-none');

        // Dismiss via OK persists per profile and stops pulsing immediately
        fireEvent.click(screen.getByTestId('header-share-onboarding-dismiss-btn'));
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        expect(shareBtn).not.toHaveClass('animate-pulse');
        unmount();

        // Same profile remount stays dismissed
        const second = render(<Header />);
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        second.unmount();

        // Second profile gets hint live when sync connects via SYNC_STATUS_UPDATED_EVENT
        mockFolderName = 'profile-bob';
        mockProfileName = 'Bob';
        const third = render(<Header />);
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        act(() => {
            notifySyncStatusUpdated({ connectedCount: 1 } as FrontendSyncOverviewStatus);
        });
        expect(screen.getByTestId('header-share-onboarding-hint')).toBeInTheDocument();
        expect(screen.getByTestId('header-paste-link-btn')).toHaveClass('animate-pulse');

        // Clicking share button dismisses hint, stops pulsing, and opens modal
        fireEvent.click(screen.getByTestId('header-paste-link-btn'));
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        expect(screen.getByTestId('header-paste-link-btn')).not.toHaveClass('animate-pulse');
        expect(screen.getByTestId('mock-quick-contact-modal')).toBeInTheDocument();
        third.unmount();

        // Opening share modal via global event (e.g. FirstStepsChecklist) also persists dismissal for that profile
        mockFolderName = 'profile-carol';
        mockProfileName = 'Carol';
        mockGetSyncOverviewStatus.mockResolvedValue({ connectedCount: 1 });
        const fourth = render(<Header />);
        expect(await screen.findByTestId('header-share-onboarding-hint')).toBeInTheDocument();
        act(() => {
            openQuickContactModal('share');
        });
        expect(localStorage.getItem('humoco_header_first_contact_hint_dismissed_profile-carol')).toBe('true');
        fourth.unmount();
    });

    it('ignores stale sync overview response resolving after a newer SYNC_STATUS_UPDATED_EVENT', async () => {
        let resolveStale!: (val: Partial<FrontendSyncOverviewStatus>) => void;
        mockGetSyncOverviewStatus.mockImplementationOnce(
            () =>
                new Promise((resolve) => {
                    resolveStale = resolve;
                }),
        );
        mockView = 'logged_in';
        mockContactsState = { contacts: [], isLoading: false, hasLoaded: true };

        render(<Header />);
        act(() => {
            notifySyncStatusUpdated({ connectedCount: 1 } as FrontendSyncOverviewStatus);
        });
        expect(screen.getByTestId('header-share-onboarding-hint')).toBeInTheDocument();

        await act(async () => {
            resolveStale({ connectedCount: 0 });
        });
        expect(screen.getByTestId('header-share-onboarding-hint')).toBeInTheDocument();
    });

    it('suppresses onboarding hint when profile scope is unavailable so no shared default key is written', () => {
        mockView = 'logged_in';
        mockFolderName = '';
        mockProfileName = '';
        mockContactsState = { contacts: [], isLoading: false, hasLoaded: true };

        render(<Header />);
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        fireEvent.click(screen.getByTestId('header-paste-link-btn'));
        expect(localStorage.getItem('humoco_header_first_contact_hint_dismissed_default')).toBeNull();
    });

    it('suppresses onboarding hint outside dashboard, on contact fetch failure, and on sync fetch failure', async () => {
        // Not on dashboard (e.g. settings): no popover hint
        mockView = 'settings';
        mockContactsState = { contacts: [], isLoading: false, hasLoaded: true };
        const settingsRender = render(<Header />);
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        settingsRender.unmount();

        // Sync fetch failure: hint stays suppressed
        mockView = 'logged_in';
        mockGetSyncOverviewStatus.mockRejectedValueOnce(new Error('sync offline'));
        const syncFailRender = render(<Header />);
        await waitFor(() => {
            expect(mockGetSyncOverviewStatus).toHaveBeenCalledTimes(1);
        });
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        expect(screen.getByTestId('header-paste-link-btn')).not.toHaveClass('animate-pulse');
        syncFailRender.unmount();

        // Contact fetch failed (hasLoaded: false, contacts: []): neither strong highlight nor hint
        mockContactsState = { contacts: [], isLoading: false, hasLoaded: false };
        render(<Header />);
        const shareBtn = screen.getByTestId('header-paste-link-btn');
        expect(shareBtn).toHaveClass('bg-theme-primary/10', 'text-theme-primary');
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
    });
});
