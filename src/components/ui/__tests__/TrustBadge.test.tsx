import { render, screen, fireEvent } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { TrustBadge } from '../TrustBadge';
import { VoucherTrustDto } from '../../../types';

let mockIsExpert = true;
const mockNavigate = vi.fn();
let mockHasNavigation = true;

vi.mock('../../../context/UiModeContext', () => ({
  useUiMode: () => ({ isExpert: mockIsExpert }),
}));

vi.mock('../../../context/NavigationContext', () => ({
  useOptionalNavigation: () => (mockHasNavigation ? { navigate: mockNavigate } : null),
}));

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown> | string) => {
      if (typeof options === 'string') return key;
      if (key === 'voucher.trustAdditionalPaths' && options?.count !== undefined) {
        return `(+${String(options.count)} Wege)`;
      }
      if (options?.percent !== undefined && options?.name !== undefined) {
        return `${key}:${String(options.percent)}%:${String(options.name)}`;
      }
      if (options?.percent !== undefined) {
        return `${key}:${String(options.percent)}%`;
      }
      if (options?.name !== undefined) {
        return `${key}:${String(options.name)}`;
      }
      return key;
    },
    i18n: { language: 'en' },
  }),
}));

describe('TrustBadge', () => {
  beforeEach(() => {
    mockIsExpert = true;
    mockHasNavigation = true;
    mockNavigate.mockClear();
  });
  it('returns null if no trust object is provided', () => {
    const { container } = render(<TrustBadge trust={null} />);
    expect(container.firstChild).toBeNull();
  });

  it('renders own voucher state with blue styling', () => {
    const trust: VoucherTrustDto = {
      score: 1.0,
      trustPercent: 100,
      isOwnVoucher: true,
      blockedByOffender: false,
      shortestHops: 0,
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
    };
    render(<TrustBadge trust={trust} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustOwn');
    expect(badge.className).toContain('sky');
  });

  it('renders high trust >= 60% via contact/guarantor with emerald green, contact name, and additional paths', () => {
    const trust: VoucherTrustDto = {
      score: 0.85,
      trustPercent: 85,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 2,
      primaryBridgeName: 'Alice Smith',
      additionalPathsCount: 1,
      viaGuarantor: true,
      bestPathNames: ['Alice Smith'],
    };
    render(<TrustBadge trust={trust} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustViaGuarantor:85%:Alice Smith (+1 Wege)');
    expect(badge.className).toContain('emerald');
  });

  it('renders medium trust 25%-59% with amber styling', () => {
    const trust: VoucherTrustDto = {
      score: 0.45,
      trustPercent: 45,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 2,
      primaryBridgeName: 'Bob',
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: ['Bob'],
    };
    render(<TrustBadge trust={trust} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustViaContact:45%:Bob');
    expect(badge.className).toContain('amber');
  });

  it('renders unknown 0% with neutral slate styling (NOT red)', () => {
    const trust: VoucherTrustDto = {
      score: 0,
      trustPercent: 0,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: null,
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
    };
    render(<TrustBadge trust={trust} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustUnknown');
    expect(badge.className).toContain('slate');
    expect(badge.className).not.toContain('rose');
    expect(badge.className).not.toContain('red');
  });

  it('renders blocked by offender with red warning styling', () => {
    const trust: VoucherTrustDto = {
      score: 0,
      trustPercent: 0,
      isOwnVoucher: false,
      blockedByOffender: true,
      shortestHops: null,
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
    };
    render(<TrustBadge trust={trust} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustOffender');
    expect(badge.className).toContain('rose');
  });

  it('renders direct trust when shortestHops is 1 and not via guarantor', () => {
    const trust: VoucherTrustDto = {
      score: 0.85,
      trustPercent: 85,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 1,
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
    };
    render(<TrustBadge trust={trust} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustDirect:85%');
  });

  it('renders network trust when no primary bridge is set', () => {
    const trust: VoucherTrustDto = {
      score: 0.3,
      trustPercent: 30,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 3,
      primaryBridgeName: null,
      additionalPathsCount: 2,
      viaGuarantor: false,
      bestPathNames: [],
    };
    render(<TrustBadge trust={trust} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustViaNetwork:30% (+2 Wege)');
  });

  it('opens explanation popover on click and stops propagation', () => {
    const trust: VoucherTrustDto = {
      score: 0.85,
      trustPercent: 85,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 2,
      primaryBridgeName: 'Alice',
      additionalPathsCount: 1,
      viaGuarantor: false,
      bestPathNames: ['Alice'],
    };
    const parentClickHandler = vi.fn();
    render(
      <div onClick={parentClickHandler}>
        <TrustBadge trust={trust} />
      </div>
    );

    const badge = screen.getByTestId('trust-badge');
    expect(screen.queryByTestId('trust-badge-popover')).toBeNull();

    fireEvent.click(badge);
    expect(screen.getByTestId('trust-badge-popover')).toBeInTheDocument();
    expect(screen.getByText('voucher.trustBadgeExplanation')).toBeInTheDocument();
    expect(screen.queryByText('voucher.trustBadgeSealNote')).toBeNull();
    expect(parentClickHandler).not.toHaveBeenCalled();

    fireEvent.click(badge);
    expect(screen.queryByTestId('trust-badge-popover')).toBeNull();
    expect(parentClickHandler).not.toHaveBeenCalled();
  });

  it('renders static badge when interactive=false without role=button or popover', () => {
    const trust: VoucherTrustDto = {
      score: 0.85,
      trustPercent: 85,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 2,
      primaryBridgeName: 'Alice',
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: ['Alice'],
    };
    render(<TrustBadge trust={trust} interactive={false} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustViaContact:85%:Alice');
    expect(badge.className).toContain('emerald');
    expect(badge).not.toHaveAttribute('role', 'button');

    fireEvent.click(badge);
    expect(screen.queryByTestId('trust-badge-popover')).toBeNull();
  });

  it('renders short non-shrinking percent lead with full tooltip in compact Expert mode', () => {
    const trust: VoucherTrustDto = {
      score: 0.85,
      trustPercent: 85,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 2,
      primaryBridgeName: 'Alice',
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: ['Alice'],
    };
    render(<TrustBadge trust={trust} interactive={false} compact />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('85%');
    expect(badge).toHaveAttribute('title', 'voucher.trustViaContact:85%:Alice');
    expect(badge).toHaveAttribute('aria-label', 'voucher.trustViaContact:85%:Alice');
    expect(badge.className).toContain('shrink-0');
    expect(badge.parentElement?.className).toContain('shrink-0');
  });

  it('does not attach compact tooltip/aria-label to own or offender badges', () => {
    const offenderTrust: VoucherTrustDto = {
      score: 1.0,
      trustPercent: 100,
      isOwnVoucher: false,
      blockedByOffender: true,
      shortestHops: 1,
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
    };
    const { rerender } = render(<TrustBadge trust={offenderTrust} interactive={false} compact />);
    let badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustOffender');
    expect(badge).not.toHaveAttribute('title');
    expect(badge).not.toHaveAttribute('aria-label');

    rerender(
      <TrustBadge
        trust={{ ...offenderTrust, blockedByOffender: false, isOwnVoucher: true }}
        interactive={false}
        compact
      />
    );
    badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustOwn');
    expect(badge).not.toHaveAttribute('title');
    expect(badge).not.toHaveAttribute('aria-label');
  });

  it('prioritizes blockedByOffender warning over own voucher and 100% trust', () => {
    const trust: VoucherTrustDto = {
      score: 1.0,
      trustPercent: 100,
      isOwnVoucher: true,
      blockedByOffender: true,
      shortestHops: 0,
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
    };
    render(<TrustBadge trust={trust} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustOffender');
    expect(badge.className).toContain('rose');
  });

  it('distinguishes community seal bridges from personal contacts and guarantors', () => {
    const trust: VoucherTrustDto = {
      score: 0.51,
      trustPercent: 51,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 2,
      primaryBridgeName: 'Bio-Verband Süd',
      primaryBridgeIsProvider: true,
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: ['Bio-Verband Süd'],
    };
    render(<TrustBadge trust={trust} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustViaSeal:51%:Bio-Verband Süd');

    fireEvent.click(badge);
    expect(screen.getByText('voucher.trustBadgeSealNote')).toBeInTheDocument();
  });

  it('uses seal-guarantor label (never guarantor-backed) when seal sits before guarantor', () => {
    const trust: VoucherTrustDto = {
      score: 0.31,
      trustPercent: 31,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 3,
      primaryBridgeName: 'Bio-Verband Süd',
      primaryBridgeIsProvider: true,
      additionalPathsCount: 0,
      viaGuarantor: true,
      bestPathNames: ['Bio-Verband Süd', 'Bürge Bob'],
    };
    render(<TrustBadge trust={trust} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustViaSealGuarantor:31%:Bio-Verband Süd');
    expect(badge).not.toHaveTextContent('voucher.trustViaGuarantor');
  });

  it('keeps direct personal contact label and omits seal note when shortestHops is 1', () => {
    const trust: VoucherTrustDto = {
      score: 0.85,
      trustPercent: 85,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 1,
      primaryBridgeName: 'Alice',
      primaryBridgeIsProvider: true,
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
    };
    render(<TrustBadge trust={trust} />);
    const badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustDirect:85%');

    fireEvent.click(badge);
    expect(screen.queryByText('voucher.trustBadgeSealNote')).toBeNull();
  });

  it('toggles popover with Enter/Space, closes on Escape with focus restore, and closes on outside click', () => {
    const trust: VoucherTrustDto = {
      score: 0.85,
      trustPercent: 85,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 1,
      primaryBridgeName: 'Alice',
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
    };
    render(
      <div>
        <button type="button" data-testid="outside-element">Outside</button>
        <TrustBadge trust={trust} />
      </div>
    );

    const badge = screen.getByTestId('trust-badge');
    badge.focus();
    expect(badge).toHaveAttribute('aria-expanded', 'false');

    fireEvent.keyDown(badge, { key: 'Enter' });
    expect(screen.getByTestId('trust-badge-popover')).toBeInTheDocument();
    expect(badge).toHaveAttribute('aria-expanded', 'true');

    // Move focus away to verify Escape returns focus to the badge trigger
    const outside = screen.getByTestId('outside-element');
    outside.focus();
    expect(document.activeElement).toBe(outside);

    fireEvent.keyDown(document, { key: 'Escape' });
    expect(screen.queryByTestId('trust-badge-popover')).toBeNull();
    expect(badge).toHaveAttribute('aria-expanded', 'false');
    expect(document.activeElement).toBe(badge);

    fireEvent.keyDown(badge, { key: ' ' });
    expect(screen.getByTestId('trust-badge-popover')).toBeInTheDocument();

    // Clicking inside the popover must keep it open; clicking outside must dismiss it
    fireEvent.mouseDown(screen.getByTestId('trust-badge-popover'));
    expect(screen.getByTestId('trust-badge-popover')).toBeInTheDocument();

    fireEvent.mouseDown(outside);
    expect(screen.queryByTestId('trust-badge-popover')).toBeNull();
  });

  it('shows incomplete signature notice instead of 100% valid explanation when voucherStatus is incomplete', () => {
    const trust: VoucherTrustDto = {
      score: 1.0,
      trustPercent: 100,
      isOwnVoucher: true,
      blockedByOffender: false,
      shortestHops: 0,
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
    };
    render(<TrustBadge trust={trust} voucherStatus="incomplete" />);

    fireEvent.click(screen.getByTestId('trust-badge'));
    expect(screen.getByTestId('trust-badge-popover')).toBeInTheDocument();
    expect(screen.getByText('voucher.trustBadgeExplanationIncomplete')).toBeInTheDocument();
    expect(screen.queryByText('voucher.trustBadgeExplanation')).not.toBeInTheDocument();
  });

  it('opens popover below badge by default when spaceBelow >= 220 and closes on scroll', () => {
    const trust: VoucherTrustDto = {
      score: 1.0,
      trustPercent: 100,
      isOwnVoucher: true,
      blockedByOffender: false,
      shortestHops: 0,
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
    };
    const origInnerHeight = window.innerHeight;
    Object.defineProperty(window, 'innerHeight', { value: 900, configurable: true });
    let rectSpy: ReturnType<typeof vi.spyOn> | undefined;
    try {
      render(<TrustBadge trust={trust} />);
      const badge = screen.getByTestId('trust-badge');
      rectSpy = vi.spyOn(badge, 'getBoundingClientRect').mockReturnValue({
        top: 260,
        bottom: 280,
        left: 100,
        right: 220,
        width: 120,
        height: 20,
        x: 100,
        y: 260,
        toJSON: () => ({}),
      });

      fireEvent.click(badge);
      const popover = screen.getByTestId('trust-badge-popover');
      expect(popover.style.top).toBe('288px');
      expect(popover.style.transform).toBe('');

      fireEvent.scroll(window);
      expect(screen.queryByTestId('trust-badge-popover')).toBeNull();
    } finally {
      rectSpy?.mockRestore();
      Object.defineProperty(window, 'innerHeight', { value: origInnerHeight, configurable: true });
    }
  });

  it('renders everyday signal labels without percentages in Simple Mode and separates 1-24% visually from 0% Unknown', () => {
    mockIsExpert = false;
    const firstConn: VoucherTrustDto = {
      score: 0.12,
      trustPercent: 12,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 3,
      primaryBridgeName: 'Anna',
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: ['Anna'],
    };
    const { rerender } = render(<TrustBadge trust={firstConn} />);
    let badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustSignalFirst · voucher.trustSourceContact:Anna');
    expect(badge.textContent).not.toMatch(/%/);
    expect(badge.className).toContain('sky');
    expect(badge.className).not.toContain('slate');

    fireEvent.click(badge);
    expect(screen.queryByTestId('trust-badge-popover-percent')).not.toBeInTheDocument();
    expect(screen.getByText('voucher.trustBadgeExplanationSimple')).toBeInTheDocument();
    expect(screen.queryByText('voucher.trustBadgeExplanation')).not.toBeInTheDocument();
    expect(screen.getByTestId('trust-badge-subjective-note')).toBeInTheDocument();

    rerender(<TrustBadge trust={firstConn} subject="person" />);
    expect(screen.getByText('voucher.trustBadgeExplanationPerson')).toBeInTheDocument();
    expect(screen.queryByText('voucher.trustBadgeExplanationSimple')).not.toBeInTheDocument();

    rerender(
      <TrustBadge
        trust={{ ...firstConn, score: 0.3, trustPercent: 30, primaryBridgeName: null }}
        compact
      />
    );
    badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustSignalGood');
    expect(badge.textContent).not.toMatch(/%/);
    expect(badge.className).toContain('amber');
    expect(badge).toHaveAttribute('title', 'voucher.trustSignalGood · voucher.trustSourceNetwork');

    rerender(
      <TrustBadge
        trust={{ ...firstConn, score: 0.85, trustPercent: 85, shortestHops: 1 }}
      />
    );
    badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustSignalStrong · voucher.trustSourceDirect');
    expect(badge.className).toContain('emerald');
  });

  it('shows verified-human label for direct level-0 contact while prioritizing offender and own flags', () => {
    mockIsExpert = false;
    const verifiedHuman: VoucherTrustDto = {
      score: 0,
      trustPercent: 0,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: null,
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
      isDirectVerifiedHuman: true,
    };
    const { rerender } = render(<TrustBadge trust={verifiedHuman} />);
    let badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustVerifiedHuman');
    expect(badge).not.toHaveTextContent('voucher.trustUnknown');
    expect(badge.className).toContain('slate');

    fireEvent.click(badge);
    expect(screen.getByText('voucher.trustBadgeVerifiedHumanNote')).toBeInTheDocument();
    expect(screen.queryByTestId('trust-badge-subjective-note')).not.toBeInTheDocument();

    rerender(<TrustBadge trust={verifiedHuman} compact interactive={false} />);
    badge = screen.getByTestId('trust-badge');
    expect(badge).toHaveTextContent('voucher.trustVerifiedHumanCompact');
    expect(badge).toHaveAttribute('title', 'voucher.trustVerifiedHuman');

    rerender(<TrustBadge trust={{ ...verifiedHuman, blockedByOffender: true }} />);
    expect(screen.getByTestId('trust-badge')).toHaveTextContent('voucher.trustOffender');

    rerender(<TrustBadge trust={{ ...verifiedHuman, isOwnVoucher: true }} />);
    expect(screen.getByTestId('trust-badge')).toHaveTextContent('voucher.trustOwn');
  });

  it('navigates to Network Atlas with targetNodeKey and clamped depth when clicking the popover path row', () => {
    const parentClick = vi.fn();
    const trust: VoucherTrustDto = {
      score: 0.3,
      trustPercent: 30,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 3,
      primaryBridgeName: 'Clara',
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: ['Clara', 'Dave'],
      targetNodeKey: 'abc123def4567890',
    };
    render(
      <div onClick={parentClick}>
        <TrustBadge trust={trust} />
      </div>,
    );
    fireEvent.click(screen.getByTestId('trust-badge'));
    fireEvent.click(screen.getByTestId('trust-badge-atlas-link'));

    expect(mockNavigate).toHaveBeenCalledTimes(1);
    expect(mockNavigate).toHaveBeenCalledWith({
      view: 'network_atlas',
      initialTargetKey: 'abc123def4567890',
      initialDepth: 3,
    });
    expect(screen.queryByTestId('trust-badge-popover')).toBeNull();
    expect(parentClick).not.toHaveBeenCalled();
  });

  it('navigates from the popover header for 1-hop contacts with targetNodeKey and subtracts guarantor hop for depth', () => {
    const directTrust: VoucherTrustDto = {
      score: 0.85,
      trustPercent: 85,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 1,
      primaryBridgeName: 'Bob',
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: [],
      targetNodeKey: 'bobkey0000000001',
    };
    const { rerender } = render(<TrustBadge trust={directTrust} />);
    fireEvent.click(screen.getByTestId('trust-badge'));
    fireEvent.click(screen.getByTestId('trust-badge-atlas-link'));

    expect(mockNavigate).toHaveBeenCalledWith({
      view: 'network_atlas',
      initialTargetKey: 'bobkey0000000001',
      initialDepth: 2,
    });

    mockNavigate.mockClear();
    rerender(
      <TrustBadge
        trust={{
          ...directTrust,
          shortestHops: 3,
          viaGuarantor: true,
          bestPathNames: ['Clara'],
          targetNodeKey: 'guarantorkey0001',
        }}
      />,
    );
    fireEvent.click(screen.getByTestId('trust-badge'));
    fireEvent.click(screen.getByTestId('trust-badge-atlas-link'));
    expect(mockNavigate).toHaveBeenCalledWith({
      view: 'network_atlas',
      initialTargetKey: 'guarantorkey0001',
      initialDepth: 2,
    });
  });

  it('omits Atlas navigation link when targetNodeKey or navigation context is absent', () => {
    const trust: VoucherTrustDto = {
      score: 0.3,
      trustPercent: 30,
      isOwnVoucher: false,
      blockedByOffender: false,
      shortestHops: 2,
      primaryBridgeName: 'Clara',
      additionalPathsCount: 0,
      viaGuarantor: false,
      bestPathNames: ['Clara'],
      targetNodeKey: null,
    };
    const { rerender } = render(<TrustBadge trust={trust} />);
    fireEvent.click(screen.getByTestId('trust-badge'));
    expect(screen.queryByTestId('trust-badge-atlas-link')).toBeNull();

    mockHasNavigation = false;
    rerender(<TrustBadge trust={{ ...trust, targetNodeKey: 'abc123def4567890' }} />);
    expect(screen.queryByTestId('trust-badge-atlas-link')).toBeNull();
  });
});
