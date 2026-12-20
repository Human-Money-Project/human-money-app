import { render, screen, act } from '@testing-library/react';
import { describe, it, expect, vi } from 'vitest';
import { Header, resolveHeaderTitleKey } from '../Header';
import { openQuickContactModal } from '../../../utils/syncEvents';

let mockView = 'logged_in';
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
    }),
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
});
