import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, it, expect, beforeEach, vi, Mock } from 'vitest';
import { CreateVoucher } from '../CreateVoucher';
import { invoke } from '@tauri-apps/api/core';
import { VoucherStandardInfo } from '../../../types';

// Mock the Tauri API
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
}));

vi.mock('@tauri-apps/plugin-log', () => ({
  info: vi.fn(),
  error: vi.fn(),
}));

vi.mock('../../../utils/log', () => ({
  logger: {
    info: vi.fn(),
    error: vi.fn(),
  },
}));

vi.mock('../../../context/SessionContext', () => ({
  useSession: () => ({
    protectAction: vi.fn((callback) => callback('test-password')),
  }),
  useOptionalSession: () => null,
}));

// Mock scrollIntoView as it's not implemented in JSDOM
window.HTMLElement.prototype.scrollIntoView = vi.fn();

describe('CreateVoucher Component (L2 Protection & Sync)', () => {
  const mockStandards: VoucherStandardInfo[] = [
    {
      id: 'freetaler_v1',
      displayName: 'FreeTaler',
      content: `name = "FreeTaler"
issuer_name = "Human Money Project"
unit = "Taler"
abbreviation = "Taler"
default_validity_duration = "P1Y"
amount_decimal_places = 4`,
    },
  ];

  const mockOnVoucherCreated = vi.fn();
  const mockOnCancel = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    (invoke as Mock).mockImplementation((cmd: string, _args?: Record<string, unknown>) => {
      if (cmd === 'get_voucher_standards') {
        return Promise.resolve(mockStandards);
      }
      if (cmd === 'get_user_profile') {
        return Promise.resolve({
          firstName: 'John',
          lastName: 'Doe',
          organization: 'Test Org',
          community: 'Test Community',
          gender: '1',
          email: 'john@example.com',
          phone: '123456789',
          url: 'https://example.com',
          coordinates: '51.16, 10.45',
          geo: ['51.11:10.93:5'],
          serviceOffer: 'Test services',
          needs: 'Test needs',
          address: {
            street: 'Test Street',
            houseNumber: '123',
            zipCode: '12345',
            city: 'Test City',
            country: 'Germany',
          },
        });
      }
      if (cmd === 'parse_standard_toml') {
        // Return a mocked VoucherStandardDefinition based on the tomlContent
        return Promise.resolve({
          immutable: {
            identity: { uuid: 'freetaler-uuid', name: 'FreeTaler', issuerId: '0:is@did:key:z6Mkexample' },
            blueprint: { unit: 'Taler', abbreviation: 'Taler', collateralType: 'personal_guarantee' },
            features: { allowPartialTransfers: true, balancesAreSummable: true, testOnly: false, amountDecimalPlaces: 4, privacyMode: 'public', allowedTTypes: [] },
            issuance: { validityDurationRange: [], issuanceMinimumValidityDuration: 'P1Y', additionalSignaturesRange: [], allowedSignatureRoles: [] },
            customRules: {},
          },
          mutable: {
            revision: 1,
            metadata: { issuerName: 'Human Money Project', keywords: [] },
            appConfig: { defaultValidityDuration: 'P1Y' },
            i18n: {},
          }
        });
      }
      return Promise.resolve(undefined);
    });
  });

  it('H10: requires explicit offline-only confirmation before issuing a real voucher with N=0', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_voucher_standards') return Promise.resolve(mockStandards);
      if (cmd === 'get_lock_protection_overview') {
        return Promise.resolve({
          status: 'none',
          readyTrustedCount: 0,
          servers: [],
          hasOfflineCachedAnchor: false,
          unresolvedIntentsCount: 0,
          pendingRestoreReconciliation: false,
        });
      }
      if (cmd === 'get_user_profile') {
        return Promise.resolve({
          firstName: 'John',
          lastName: 'Doe',
          gender: '1',
          serviceOffer: 'Test services',
          address: { city: 'Test City' },
        });
      }
      if (cmd === 'parse_standard_toml') {
        return Promise.resolve({
          immutable: {
            identity: { uuid: 'freetaler-uuid', name: 'FreeTaler', issuerId: '0:is@did:key:z6Mkexample' },
            blueprint: { unit: 'Taler', abbreviation: 'Taler', collateralType: 'personal_guarantee' },
            features: { allowPartialTransfers: true, balancesAreSummable: true, testOnly: false, amountDecimalPlaces: 4, privacyMode: 'public', allowedTTypes: [] },
            issuance: { validityDurationRange: [], issuanceMinimumValidityDuration: 'P1Y', additionalSignaturesRange: [], allowedSignatureRoles: [] },
            customRules: {},
          },
          mutable: {
            revision: 1,
            metadata: { issuerName: 'Human Money Project', keywords: [] },
            appConfig: { defaultValidityDuration: 'P1Y' },
            i18n: {},
          },
        });
      }
      if (cmd === 'create_new_voucher') {
        return Promise.resolve({ localInstanceId: 'v-offline', status: 'Active' });
      }
      return Promise.resolve(undefined);
    });

    const { container } = render(
      <CreateVoucher onVoucherCreated={mockOnVoucherCreated} onCancel={mockOnCancel} />
    );

    await userEvent.selectOptions(await screen.findByLabelText(/Voucher Type/i), 'freetaler_v1');
    await userEvent.type(screen.getByLabelText(/Amount \(e\.g\., 60\)/i), '15');

    // Switch to Real Voucher mode
    await userEvent.click(screen.getByTestId('voucher-mode-real'));
    const warningDialog = await screen.findByRole('dialog');
    await userEvent.click(within(warningDialog).getByRole('button', { name: /Create Real Voucher/i }));

    const offlineCheckbox = await screen.findByTestId('voucher-confirm-offline-only');
    expect(offlineCheckbox).not.toBeChecked();

    // Attempting to submit without ticking offline confirmation must block submission
    const submitButton = container.querySelector('form button[type="submit"]') as HTMLButtonElement;
    await userEvent.click(submitButton);
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();

    // Ticking offline-only confirmation unlocks submission with allowOfflineOnly=true
    await userEvent.click(offlineCheckbox);
    expect(offlineCheckbox).toBeChecked();

    await userEvent.click(submitButton);
    const confirmDialog = await screen.findByRole('dialog');
    await userEvent.click(within(confirmDialog).getByRole('button', { name: /Create Voucher/i }));

    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith(
        'create_new_voucher',
        expect.objectContaining({
          data: expect.objectContaining({
            nonRedeemableTestVoucher: false,
            allowOfflineOnly: true,
          }),
        }),
      );
    });
  });

  it('H10: opens TOCTOU L2-unavailable modal on error.voucher.l2AnchorUnavailable and allows offline-only retry', async () => {
    let createAttempt = 0;
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_voucher_standards') return Promise.resolve(mockStandards);
      if (cmd === 'get_lock_protection_overview') {
        return Promise.resolve({
          status: 'ready',
          readyTrustedCount: 1,
          servers: [],
          hasOfflineCachedAnchor: false,
          unresolvedIntentsCount: 0,
          pendingRestoreReconciliation: false,
        });
      }
      if (cmd === 'get_user_profile') {
        return Promise.resolve({
          firstName: 'John',
          lastName: 'Doe',
          gender: '1',
          serviceOffer: 'Test services',
          address: { city: 'Test City' },
        });
      }
      if (cmd === 'parse_standard_toml') {
        return Promise.resolve({
          immutable: {
            identity: { uuid: 'freetaler-uuid', name: 'FreeTaler', issuerId: '0:is@did:key:z6Mkexample' },
            blueprint: { unit: 'Taler', abbreviation: 'Taler', collateralType: 'personal_guarantee' },
            features: { allowPartialTransfers: true, balancesAreSummable: true, testOnly: false, amountDecimalPlaces: 4, privacyMode: 'public', allowedTTypes: [] },
            issuance: { validityDurationRange: [], issuanceMinimumValidityDuration: 'P1Y', additionalSignaturesRange: [], allowedSignatureRoles: [] },
            customRules: {},
          },
          mutable: {
            revision: 1,
            metadata: { issuerName: 'Human Money Project', keywords: [] },
            appConfig: { defaultValidityDuration: 'P1Y' },
            i18n: {},
          },
        });
      }
      if (cmd === 'create_new_voucher') {
        createAttempt += 1;
        if (createAttempt === 1) {
          return Promise.reject({
            code: 'error.voucher.l2AnchorUnavailable',
            message: 'All lock servers unreachable',
          });
        }
        return Promise.resolve({ localInstanceId: 'v-fallback', status: 'Active' });
      }
      return Promise.resolve(undefined);
    });

    const { container } = render(
      <CreateVoucher onVoucherCreated={mockOnVoucherCreated} onCancel={mockOnCancel} />
    );

    await userEvent.selectOptions(await screen.findByLabelText(/Voucher Type/i), 'freetaler_v1');
    await userEvent.type(screen.getByLabelText(/Amount \(e\.g\., 60\)/i), '25');

    await userEvent.click(screen.getByTestId('voucher-mode-real'));
    const warningDialog = await screen.findByRole('dialog');
    await userEvent.click(within(warningDialog).getByRole('button', { name: /Create Real Voucher/i }));

    await waitFor(() => {
      expect(screen.queryByTestId('voucher-confirm-offline-only')).not.toBeInTheDocument();
    });

    const submitButton = container.querySelector('form button[type="submit"]') as HTMLButtonElement;
    await userEvent.click(submitButton);
    const confirmDialog = await screen.findByRole('dialog');
    await userEvent.click(within(confirmDialog).getByRole('button', { name: /Create Voucher/i }));

    const retryBtn = await screen.findByTestId('l2-unavailable-retry-btn');
    const offlineBtn = await screen.findByTestId('l2-unavailable-offline-btn');
    expect(retryBtn).toBeInTheDocument();
    expect(offlineBtn).toBeInTheDocument();

    await userEvent.click(offlineBtn);

    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith(
        'create_new_voucher',
        expect.objectContaining({
          data: expect.objectContaining({
            nonRedeemableTestVoucher: false,
            allowOfflineOnly: true,
          }),
        }),
      );
    });
  });

  it('H10: retries online with forceReprobe=true from L2-unavailable modal', async () => {
    let createAttempt = 0;
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_voucher_standards') return Promise.resolve(mockStandards);
      if (cmd === 'get_lock_protection_overview') {
        return Promise.resolve({
          status: 'ready',
          readyTrustedCount: 1,
          servers: [],
          hasOfflineCachedAnchor: false,
          unresolvedIntentsCount: 0,
          pendingRestoreReconciliation: false,
        });
      }
      if (cmd === 'get_user_profile') {
        return Promise.resolve({
          firstName: 'John',
          lastName: 'Doe',
          gender: '1',
          address: { city: 'Test City' },
        });
      }
      if (cmd === 'parse_standard_toml') {
        return Promise.resolve({
          immutable: {
            identity: { uuid: 'freetaler-uuid', name: 'FreeTaler', issuerId: '0:is@did:key:z6Mkexample' },
            blueprint: { unit: 'Taler', abbreviation: 'Taler', collateralType: 'personal_guarantee' },
            features: { allowPartialTransfers: true, balancesAreSummable: true, testOnly: false, amountDecimalPlaces: 4, privacyMode: 'public', allowedTTypes: [] },
            issuance: { validityDurationRange: [], issuanceMinimumValidityDuration: 'P1Y', additionalSignaturesRange: [], allowedSignatureRoles: [] },
            customRules: {},
          },
          mutable: {
            revision: 1,
            metadata: { issuerName: 'Human Money Project', keywords: [] },
            appConfig: { defaultValidityDuration: 'P1Y' },
            i18n: {},
          },
        });
      }
      if (cmd === 'create_new_voucher') {
        createAttempt += 1;
        if (createAttempt === 1) {
          return Promise.reject({
            code: 'error.voucher.l2AnchorUnavailable',
            message: 'All lock servers unreachable',
          });
        }
        return Promise.resolve({ localInstanceId: 'v-reprobed', status: 'Active' });
      }
      return Promise.resolve(undefined);
    });

    const { container } = render(
      <CreateVoucher onVoucherCreated={mockOnVoucherCreated} onCancel={mockOnCancel} />
    );

    await userEvent.selectOptions(await screen.findByLabelText(/Voucher Type/i), 'freetaler_v1');
    await userEvent.type(screen.getByLabelText(/Amount \(e\.g\., 60\)/i), '25');
    await userEvent.click(screen.getByTestId('voucher-mode-real'));
    const warningDialog = await screen.findByRole('dialog');
    await userEvent.click(within(warningDialog).getByRole('button', { name: /Create Real Voucher/i }));

    const submitButton = container.querySelector('form button[type="submit"]') as HTMLButtonElement;
    await userEvent.click(submitButton);
    const confirmDialog = await screen.findByRole('dialog');
    await userEvent.click(within(confirmDialog).getByRole('button', { name: /Create Voucher/i }));

    const retryBtn = await screen.findByTestId('l2-unavailable-retry-btn');
    await userEvent.click(retryBtn);

    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith(
        'create_new_voucher',
        expect.objectContaining({
          data: expect.objectContaining({
            allowOfflineOnly: false,
            forceReprobe: true,
          }),
        }),
      );
    });
  });

  it('displays blocking sync alert and disables creation when walletSyncAlert is fork_detected', async () => {
    const baseImpl = (invoke as Mock).getMockImplementation();
    (invoke as Mock).mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_app_config') {
        return Promise.resolve({
          uiPreferences: { uiMode: 'simple' },
          lifecycle: {
            pendingRestoreL2Reconciliation: false,
            backupDirty: false,
            walletSyncAlert: {
              kind: 'fork_detected',
              mirrorWriteUrl: 'https://sync.example/sync.php',
              localEpoch: 2,
              localTxNonce: 4,
              remoteEpoch: 3,
              remoteTxNonce: 5,
              detectedAt: '2026-11-28T00:00:00Z',
              hasSignedAckProof: false,
            },
          },
        });
      }
      return baseImpl ? baseImpl(cmd, args) : Promise.resolve(undefined);
    });

    const { container } = render(
      <CreateVoucher onVoucherCreated={mockOnVoucherCreated} onCancel={mockOnCancel} />
    );

    expect(
      await screen.findByText(/Abweichender Synchronisationsstand erkannt|Conflicting sync state detected/i)
    ).toBeInTheDocument();
    const submitButton = container.querySelector('form button[type="submit"]') as HTMLButtonElement;
    expect(submitButton).toBeDisabled();
  });

  it('N=1: allows selecting a single neutral regional server and warns when using own server for co-signed vouchers', async () => {
    const ownPub = '11'.repeat(32);
    const regionalPub = '22'.repeat(32);
    const baseImpl = (invoke as Mock).getMockImplementation();
    (invoke as Mock).mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_voucher_standards') {
        return Promise.resolve([
          ...mockStandards,
          {
            id: 'minuto_v1',
            displayName: 'Minuto',
            content: 'name = "Minuto"\nunit = "Minuto"',
          },
        ]);
      }
      if (cmd === 'parse_standard_toml' && String(args?.tomlContent ?? '').includes('Minuto')) {
        return Promise.resolve({
          immutable: {
            identity: { uuid: 'minuto-uuid', name: 'Minuto', abbreviation: 'Min' },
            blueprint: { unit: 'Minuto', abbreviation: 'Min', amountDecimalPlaces: 0 },
            issuance: {
              additionalSignaturesRange: [2, 2],
              allowedSignatureRoles: ['guarantor'],
            },
            features: { testOnly: false },
            customRules: {},
          },
          mutable: {
            appConfig: { defaultValidityDuration: 'P3Y' },
            metadata: {},
            i18n: { en: { description: 'Minuto voucher' } },
          },
        });
      }
      if (cmd === 'get_lock_protection_overview') {
        return Promise.resolve({
          status: 'ready',
          readyTrustedCount: 2,
          hasOfflineCachedAnchor: false,
          unresolvedIntentsCount: 0,
          pendingRestoreReconciliation: false,
          expectedLockPub: ownPub,
          expectedSource: 'live',
          servers: [
            {
              writeUrl: 'https://my-own.example/sync.php',
              readUrl: 'https://my-own.example/d',
              adminPub: 'aa'.repeat(32),
              lockPub: ownPub,
              source: 'own',
              status: 'ok',
              trusted: true,
              allowPowTickets: true,
              maxRetentionQuarter: 8160,
              probedAtSecs: 1_760_000_000,
            },
            {
              writeUrl: 'https://regional-club.example/sync.php',
              readUrl: 'https://regional-club.example/d',
              adminPub: 'bb'.repeat(32),
              lockPub: regionalPub,
              source: 'public',
              status: 'ok',
              trusted: true,
              allowPowTickets: true,
              maxRetentionQuarter: 8160,
              probedAtSecs: 1_760_000_000,
            },
          ],
        });
      }
      if (cmd === 'create_new_voucher') {
        return Promise.resolve({ localInstanceId: 'v-planb-n1', status: 'Incomplete' });
      }
      return baseImpl ? baseImpl(cmd, args) : Promise.resolve(undefined);
    });

    const { container } = render(
      <CreateVoucher onVoucherCreated={mockOnVoucherCreated} onCancel={mockOnCancel} />
    );

    // Select Minuto (co-signed standard) and switch to real voucher mode
    await userEvent.selectOptions(await screen.findByLabelText(/Voucher Type/i), 'minuto_v1');
    await userEvent.type(screen.getByLabelText(/Amount \(e\.g\., 60\)/i), '60');
    await userEvent.click(screen.getByTestId('voucher-mode-real'));
    const warningDialog = await screen.findByRole('dialog');
    await userEvent.click(within(warningDialog).getByRole('button', { name: /Create Real Voucher/i }));

    // Initially only own server is selected -> everyday explanation & soft own-server warning appear
    expect(await screen.findByTestId('voucher-l2-simple-hint')).toBeInTheDocument();
    expect(await screen.findByTestId('cosigner-own-server-only-warning')).toBeInTheDocument();
    expect(screen.getByTestId('voucher-auto-lock-notice')).toHaveTextContent('my-own.example');

    // Open single-select radio picker and choose regional-club.example
    await userEvent.click(screen.getByTestId('voucher-lock-server-picker-toggle'));
    await userEvent.click(screen.getByTestId(`lock-server-option-${regionalPub}`));

    // Own-server warning disappears and summary shows selected neutral regional server
    await waitFor(() => {
      expect(screen.queryByTestId('cosigner-own-server-only-warning')).not.toBeInTheDocument();
    });
    expect(screen.getByTestId('voucher-auto-lock-notice')).toHaveTextContent('regional-club.example');

    const submitButton = container.querySelector('form button[type="submit"]') as HTMLButtonElement;
    await userEvent.click(submitButton);
    const confirmDialog = await screen.findByRole('dialog');
    await userEvent.click(within(confirmDialog).getByRole('button', { name: /Create Voucher/i }));

    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith(
        'create_new_voucher',
        expect.objectContaining({
          data: expect.objectContaining({
            selectedLockPub: regionalPub,
            allowOfflineOnly: false,
          }),
        }),
      );
    });
  });

  it('N=1: allows choosing explicit offline-only option in single-select protection picker', async () => {
    const regionalPub = '22'.repeat(32);
    const baseImpl = (invoke as Mock).getMockImplementation();
    (invoke as Mock).mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_lock_protection_overview') {
        return Promise.resolve({
          status: 'ready',
          readyTrustedCount: 1,
          hasOfflineCachedAnchor: false,
          unresolvedIntentsCount: 0,
          pendingRestoreReconciliation: false,
          expectedLockPub: regionalPub,
          expectedSource: 'live',
          servers: [
            {
              writeUrl: 'https://regional-club.example/sync.php',
              readUrl: 'https://regional-club.example/d',
              adminPub: 'aa'.repeat(32),
              lockPub: regionalPub,
              source: 'public',
              status: 'ok',
              trusted: true,
              allowPowTickets: true,
              maxRetentionQuarter: 8160,
              probedAtSecs: 1_760_000_000,
            },
          ],
        });
      }
      if (cmd === 'create_new_voucher') {
        return Promise.resolve({ localInstanceId: 'v-offline-radio', status: 'Active' });
      }
      return baseImpl ? baseImpl(cmd, args) : Promise.resolve(undefined);
    });

    const { container } = render(
      <CreateVoucher onVoucherCreated={mockOnVoucherCreated} onCancel={mockOnCancel} />
    );

    await userEvent.selectOptions(await screen.findByLabelText(/Voucher Type/i), 'freetaler_v1');
    await userEvent.type(screen.getByLabelText(/Amount \(e\.g\., 60\)/i), '10');
    await userEvent.click(screen.getByTestId('voucher-mode-real'));
    const warningDialog = await screen.findByRole('dialog');
    await userEvent.click(within(warningDialog).getByRole('button', { name: /Create Real Voucher/i }));

    await userEvent.click(await screen.findByTestId('voucher-lock-server-picker-toggle'));
    await userEvent.click(screen.getByTestId('lock-server-option-offline-only'));
    expect(screen.getByTestId('voucher-auto-lock-notice')).toHaveTextContent(/offline-only|nur Offline/i);

    const submitButton = container.querySelector('form button[type="submit"]') as HTMLButtonElement;
    await userEvent.click(submitButton);
    const confirmDialog = await screen.findByRole('dialog');
    await userEvent.click(within(confirmDialog).getByRole('button', { name: /Create Voucher/i }));

    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith(
        'create_new_voucher',
        expect.objectContaining({
          data: expect.objectContaining({
            allowOfflineOnly: true,
            explicitOfflineOnly: true,
          }),
        }),
      );
    });
    const createCall = (invoke as Mock).mock.calls.find((c) => c[0] === 'create_new_voucher');
    expect(createCall?.[1]?.data?.selectedLockPub).toBeUndefined();
  });

  it('shows cached online protection accurately in the confirmation modal when offline-cached anchor is ready', async () => {
    const baseImpl = (invoke as Mock).getMockImplementation();
    (invoke as Mock).mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'get_lock_protection_overview') {
        return Promise.resolve({
          status: 'ready',
          readyTrustedCount: 0,
          hasOfflineCachedAnchor: true,
          unresolvedIntentsCount: 0,
          pendingRestoreReconciliation: false,
          servers: [],
        });
      }
      return baseImpl ? baseImpl(cmd, args) : Promise.resolve(undefined);
    });

    const { container } = render(
      <CreateVoucher onVoucherCreated={mockOnVoucherCreated} onCancel={mockOnCancel} />,
    );

    await userEvent.selectOptions(await screen.findByLabelText(/Voucher Type/i), 'freetaler_v1');
    await userEvent.type(screen.getByLabelText(/Amount \(e\.g\., 60\)/i), '10');
    await userEvent.click(screen.getByTestId('voucher-mode-real'));
    const warningDialog = await screen.findByRole('dialog');
    await userEvent.click(within(warningDialog).getByRole('button', { name: /Create Real Voucher/i }));

    const submitButton = container.querySelector('form button[type="submit"]') as HTMLButtonElement;
    await userEvent.click(submitButton);
    const confirmDialog = await screen.findByRole('dialog');
    expect(within(confirmDialog).getByTestId('create-confirm-protection')).toHaveTextContent(
      /cached locally|zwischengespeichert/i,
    );
  });
});
