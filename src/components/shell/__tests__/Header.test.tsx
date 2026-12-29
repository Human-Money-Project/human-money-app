import { render, screen, act, fireEvent } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { Header, resolveHeaderTitleKey } from '../Header';
import { openQuickContactModal } from '../../../utils/syncEvents';

let mockView = 'logged_in';
let mockFolderName = 'profile-alice';
let mockProfileName = 'Alice';
let mockContactsState: { contacts: unknown[]; isLoading: boolean; hasLoaded: boolean } = {
    contacts: [{ did: 'did:key:zExisting' }],
    isLoading: false,
    hasLoaded: true,
};
const mockQuickModalRender = vi.fn();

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

    it('highlights share button and shows one-time hint on dashboard only when contacts loaded empty', () => {
        mockView = 'logged_in';
        mockContactsState = { contacts: [], isLoading: false, hasLoaded: true };

        const { unmount } = render(<Header />);
        const shareBtn = screen.getByTestId('header-paste-link-btn');
        expect(shareBtn).toHaveClass('bg-theme-primary', 'text-white');
        expect(screen.getByTestId('header-share-onboarding-hint')).toBeInTheDocument();

        // Dismiss via OK persists per profile
        fireEvent.click(screen.getByTestId('header-share-onboarding-dismiss-btn'));
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        unmount();

        // Same profile remount stays dismissed
        const second = render(<Header />);
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        second.unmount();

        // Second profile still sees the hint
        mockFolderName = 'profile-bob';
        mockProfileName = 'Bob';
        const third = render(<Header />);
        expect(screen.getByTestId('header-share-onboarding-hint')).toBeInTheDocument();

        // Clicking share button dismisses hint and opens modal
        fireEvent.click(screen.getByTestId('header-paste-link-btn'));
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        expect(screen.getByTestId('mock-quick-contact-modal')).toBeInTheDocument();
        third.unmount();

        // Opening share modal via global event (e.g. FirstStepsChecklist) also persists dismissal for that profile
        mockFolderName = 'profile-carol';
        mockProfileName = 'Carol';
        const fourth = render(<Header />);
        expect(screen.getByTestId('header-share-onboarding-hint')).toBeInTheDocument();
        act(() => {
            openQuickContactModal('share');
        });
        expect(localStorage.getItem('humoco_header_first_contact_hint_dismissed_profile-carol')).toBe('true');
        fourth.unmount();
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

    it('suppresses onboarding hint outside dashboard and when contact fetch has not succeeded', () => {
        // Not on dashboard (e.g. settings): highlight stays subtle if empty, no popover hint
        mockView = 'settings';
        mockContactsState = { contacts: [], isLoading: false, hasLoaded: true };
        const settingsRender = render(<Header />);
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
        settingsRender.unmount();

        // Fetch failed (hasLoaded: false, contacts: []): neither strong highlight nor hint
        mockView = 'logged_in';
        mockContactsState = { contacts: [], isLoading: false, hasLoaded: false };
        render(<Header />);
        const shareBtn = screen.getByTestId('header-paste-link-btn');
        expect(shareBtn).toHaveClass('bg-theme-primary/10', 'text-theme-primary');
        expect(screen.queryByTestId('header-share-onboarding-hint')).not.toBeInTheDocument();
    });
});
