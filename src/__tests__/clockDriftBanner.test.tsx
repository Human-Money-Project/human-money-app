import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import App from '../App';

const mockNavigate = vi.fn();
const mockConfirmForwardClockAdvance = vi.fn().mockResolvedValue({
  isUnlocked: true,
  hasCachedSession: true,
  accessMode: 'full',
  baseAccessMode: 'full',
  clockDriftDetected: false,
  forwardClockDriftDetected: false,
});
const mockRefreshSessionStatus = vi.fn().mockResolvedValue(undefined);
const mockSessionState = {
  isForkLocked: false,
  isRecoveryRequired: false,
  clearLocks: vi.fn(),
  isAuthenticated: true,
  clockDriftDetected: false,
  forwardClockDriftDetected: false,
  refreshSessionStatus: mockRefreshSessionStatus,
  protectAction: vi.fn(async (fn: (pwd: string | null) => Promise<unknown>) => fn(null)),
};
const mockNavState = {
  appState: { view: 'dashboard' },
  navigate: mockNavigate,
  pendingDroppedFile: null,
  setPendingDroppedFile: vi.fn(),
};

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn().mockResolvedValue([]),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock('@tauri-apps/plugin-fs', () => ({
  readFile: vi.fn(),
}));

vi.mock('../services/updateService', () => ({
  updateService: {
    checkForUpdates: vi.fn().mockResolvedValue(null),
  },
}));

vi.mock('../services/authService', () => ({
  authService: {
    confirmForwardClockAdvance: (...args: unknown[]) => mockConfirmForwardClockAdvance(...args),
  },
}));

vi.mock('../context/SessionContext', () => ({
  SessionProvider: ({ children }: { children: React.ReactNode }) => <>{children}</>,
  useSession: () => mockSessionState,
  useOptionalSession: () => mockSessionState,
}));

vi.mock('../context/UiModeContext', () => ({
  UiModeProvider: ({ children }: { children: React.ReactNode }) => <>{children}</>,
}));

vi.mock('../context/NavigationContext', () => ({
  NavigationProvider: ({ children }: { children: React.ReactNode }) => <>{children}</>,
  useNavigation: () => mockNavState,
}));

vi.mock('../components/shell/Sidebar', () => ({
  Sidebar: () => <div data-testid="sidebar" />,
}));
vi.mock('../components/shell/Header', () => ({
  Header: () => <div data-testid="header" />,
}));
vi.mock('../components/shell/AppRouter', () => ({
  AppRouter: () => <div data-testid="router" />,
}));
vi.mock('../components/shell/GlobalFileDropZone', () => ({
  GlobalFileDropZone: ({ children }: { children: React.ReactNode }) => <>{children}</>,
}));
vi.mock('../components/auth/GuardianReleaseModal', () => ({
  GuardianReleaseModal: () => null,
}));
vi.mock('../components/profile/GlobalProfileEditorModal', () => ({
  GlobalProfileEditorModal: () => null,
}));
vi.mock('../components/wallet/SetupChecklistModal', () => ({
  SetupChecklistModal: () => null,
}));
vi.mock('../components/shell/EventToastStack', () => ({
  EventToastStack: () => null,
}));
vi.mock('../components/auth/ForkLockOverlay', () => ({
  ForkLockOverlay: () => null,
}));

describe('Law 4 (#11) global clock drift warning banner', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockSessionState.isAuthenticated = true;
    mockSessionState.clockDriftDetected = false;
    mockSessionState.forwardClockDriftDetected = false;
    mockConfirmForwardClockAdvance.mockResolvedValue({
      isUnlocked: true,
      hasCachedSession: true,
      accessMode: 'full',
      baseAccessMode: 'full',
      clockDriftDetected: false,
      forwardClockDriftDetected: false,
    });
    mockNavState.appState = { view: 'dashboard' };
  });

  it('does not render clock drift banner when device clock is healthy', () => {
    render(<App />);
    expect(screen.queryByTestId('clock-drift-banner')).not.toBeInTheDocument();
  });

  it('renders warning banner without confirm button on backward clock drift', () => {
    mockSessionState.clockDriftDetected = true;
    mockSessionState.forwardClockDriftDetected = false;
    render(<App />);
    const banner = screen.getByTestId('clock-drift-banner');
    expect(banner).toBeInTheDocument();
    expect(banner).toHaveTextContent(/clock|geräteuhr/i);
    expect(screen.queryByTestId('confirm-forward-clock-btn')).not.toBeInTheDocument();
  });

  it('renders forward clock confirmation button when forwardClockDriftDetected is true and invokes backend command on click', async () => {
    mockSessionState.clockDriftDetected = true;
    mockSessionState.forwardClockDriftDetected = true;
    render(<App />);
    const btn = screen.getByTestId('confirm-forward-clock-btn');
    expect(btn).toBeInTheDocument();
    fireEvent.click(btn);
    await waitFor(() => {
      expect(mockSessionState.protectAction).toHaveBeenCalledWith(expect.any(Function), {
        requireFullAccess: true,
      });
      expect(mockConfirmForwardClockAdvance).toHaveBeenCalledTimes(1);
      expect(mockRefreshSessionStatus).toHaveBeenCalledTimes(1);
    });
  });

  it('hides clock drift banner while logged out', () => {
    mockSessionState.isAuthenticated = false;
    mockSessionState.clockDriftDetected = true;
    mockNavState.appState = { view: 'needs_login' };
    render(<App />);
    expect(screen.queryByTestId('clock-drift-banner')).not.toBeInTheDocument();
  });
});
