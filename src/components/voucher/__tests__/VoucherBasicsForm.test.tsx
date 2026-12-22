import { render, screen, fireEvent } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { VoucherBasicsForm } from '../VoucherBasicsForm';
import { VoucherStandardDefinition, UiMode } from '../../../types';
import { UiModeProvider } from '../../../context/UiModeContext';

const mockStandardsWithNames = [
    { id: 'freetaler_v1', displayName: 'FreeTaler', content: '...' },
    { id: 'minuto_v1', displayName: 'Minuto', content: '...' },
];

const mockParsedStandard: VoucherStandardDefinition = {
    immutable: {
        identity: { uuid: 'freetaler-uuid', name: 'FreeTaler', issuerId: '0:is@did:key:z6Mkexample' },
        blueprint: { unit: 'Taler', abbreviation: 'Taler', collateralType: 'personal_guarantee' },
        features: {
            allowPartialTransfers: true,
            balancesAreSummable: true,
            testOnly: false,
            amountDecimalPlaces: 4,
            privacyMode: 'public',
            allowedTTypes: [],
        },
        issuance: {
            validityDurationRange: [],
            issuanceMinimumValidityDuration: 'P1Y',
            additionalSignaturesRange: [],
            allowedSignatureRoles: [],
        },
        customRules: {},
    },
    mutable: {
        revision: 1,
        metadata: { issuerName: 'Human Money Project', keywords: [] },
        appConfig: { defaultValidityDuration: 'P1Y' },
        i18n: {},
    },
};

function renderForm(
    overrides?: Partial<React.ComponentProps<typeof VoucherBasicsForm>>,
    uiMode: UiMode = 'simple',
) {
    return render(
        <UiModeProvider initialMode={uiMode}>
            <VoucherBasicsForm
                standards={mockStandardsWithNames}
                selectedStandardId=""
                onStandardChange={() => {}}
                amount=""
                onAmountChange={() => {}}
                validityValue={1}
                onValidityValueChange={() => {}}
                validityUnit="Y"
                onValidityUnitChange={() => {}}
                nonRedeemable={false}
                onNonRedeemableChange={() => {}}
                isLoading={false}
                errors={{}}
                standardRef={{ current: null }}
                amountRef={{ current: null }}
                {...overrides}
            />
        </UiModeProvider>
    );
}

describe('VoucherBasicsForm', () => {
    beforeEach(() => {
        localStorage.clear();
    });

    it('renders human-readable standard names in the dropdown', () => {
        renderForm();

        const option = screen.getByText('FreeTaler');
        expect(option).toBeInTheDocument();
        expect(option.tagName).toBe('OPTION');

        // Also verify the raw ID is NOT shown as text
        const rawOption = screen.queryByText('freetaler_v1');
        expect(rawOption).toBeNull();
    });

    it('hides manage-standards and validity disclosure in simple mode and shows them in expert mode', async () => {
        const onManageStandards = vi.fn();

        const { unmount } = renderForm({ onManageStandards });
        expect(screen.queryByTestId('manage-standards-button')).not.toBeInTheDocument();
        expect(screen.queryByTestId('voucher-validity-toggle')).not.toBeInTheDocument();
        unmount();

        renderForm({ onManageStandards }, 'expert');

        const manageBtn = screen.getByTestId('manage-standards-button');
        expect(manageBtn).toBeInTheDocument();
        expect(screen.getByTestId('voucher-validity-toggle')).toBeInTheDocument();

        await userEvent.click(manageBtn);
        expect(onManageStandards).toHaveBeenCalledTimes(1);
    });

    it('renders short standard description when parsedStandard is provided', () => {
        renderForm({
            selectedStandardId: 'freetaler_v1',
            parsedStandard: mockParsedStandard,
        });

        const summary = screen.getByTestId('standard-short-description');
        expect(summary).toHaveTextContent('FreeTaler — Voucher denominated in Taler.');
    });

    it('propagates standard, amount, and test/real mode callbacks and styles errors', () => {
        const onStandardChange = vi.fn();
        const onAmountChange = vi.fn();
        const onNonRedeemableChange = vi.fn();

        const { container } = renderForm({
            onStandardChange,
            onAmountChange,
            onNonRedeemableChange,
            nonRedeemable: true,
            errors: { standard: true, amount: true },
        });

        const typeSelect = container.querySelector('#voucher-type') as HTMLSelectElement;
        expect(typeSelect.className).toContain('border-rose-500');
        fireEvent.change(typeSelect, { target: { value: 'minuto_v1' } });
        expect(onStandardChange).toHaveBeenCalledWith('minuto_v1');

        const amountInput = container.querySelector('#voucher-amount') as HTMLInputElement;
        expect(amountInput.className).toContain('border-rose-500');
        fireEvent.change(amountInput, { target: { value: '12.50' } });
        expect(onAmountChange).toHaveBeenCalledWith('12.50');

        fireEvent.click(screen.getByTestId('voucher-mode-real'));
        expect(onNonRedeemableChange).toHaveBeenCalledWith(false);
    });

    it('expands validity disclosure in expert mode and propagates validity value and unit changes', () => {
        const onValidityValueChange = vi.fn();
        const onValidityUnitChange = vi.fn();

        renderForm(
            {
                onValidityValueChange,
                onValidityUnitChange,
            },
            'expert',
        );

        fireEvent.click(screen.getByTestId('voucher-validity-toggle'));
        const content = screen.getByTestId('voucher-validity-content');

        const valInput = content.querySelector('input[type="number"]') as HTMLInputElement;
        fireEvent.change(valInput, { target: { value: '3' } });
        expect(onValidityValueChange).toHaveBeenCalledWith(3);

        const unitSelect = content.querySelector('select') as HTMLSelectElement;
        fireEvent.change(unitSelect, { target: { value: 'M' } });
        expect(onValidityUnitChange).toHaveBeenCalledWith('M');
    });

    it('locks real voucher mode and shows explanatory hint when isTestOnlyLocked is true', () => {
        const onNonRedeemableChange = vi.fn();
        renderForm({
            nonRedeemable: true,
            isTestOnlyLocked: true,
            onNonRedeemableChange,
        });

        const realBtn = screen.getByTestId('voucher-mode-real') as HTMLButtonElement;
        expect(realBtn).toBeDisabled();
        expect(screen.getByTestId('voucher-test-only-lock-hint')).toBeInTheDocument();

        fireEvent.click(realBtn);
        expect(onNonRedeemableChange).not.toHaveBeenCalled();
    });

    it('renders all 4 signature-requirement UI states cleanly based on standard issuance rules', () => {
        // 1. max == 0 -> hidden
        const { rerender } = renderForm({ parsedStandard: mockParsedStandard });
        expect(screen.queryByTestId('required-signatures-readonly')).not.toBeInTheDocument();
        expect(screen.queryByTestId('required-signatures-card')).not.toBeInTheDocument();
        expect(screen.queryByTestId('required-signatures-advanced-toggle')).not.toBeInTheDocument();

        // 2. min == max && 1 role (Minuto [2, 2]) -> read-only info box
        const minutoLike: VoucherStandardDefinition = {
            ...mockParsedStandard,
            immutable: {
                ...mockParsedStandard.immutable,
                issuance: {
                    ...mockParsedStandard.immutable.issuance,
                    additionalSignaturesRange: [2, 2],
                    allowedSignatureRoles: ['guarantor'],
                },
            },
        };
        rerender(
            <UiModeProvider initialMode="simple">
                <VoucherBasicsForm
                    standards={mockStandardsWithNames}
                    selectedStandardId="minuto_v1"
                    onStandardChange={() => {}}
                    amount=""
                    onAmountChange={() => {}}
                    validityValue={1}
                    onValidityValueChange={() => {}}
                    validityUnit="Y"
                    onValidityUnitChange={() => {}}
                    nonRedeemable={true}
                    onNonRedeemableChange={() => {}}
                    isLoading={false}
                    errors={{}}
                    standardRef={{ current: null }}
                    amountRef={{ current: null }}
                    parsedStandard={minutoLike}
                />
            </UiModeProvider>
        );
        expect(screen.getByTestId('required-signatures-readonly')).toBeInTheDocument();
        expect(screen.queryByTestId('required-sig-inc-guarantor')).not.toBeInTheDocument();

        // 3. min > 0 && min < max ([1, 10]) -> visible stepper card in simple mode
        const onReqChange = vi.fn();
        const variableStd: VoucherStandardDefinition = {
            ...mockParsedStandard,
            immutable: {
                ...mockParsedStandard.immutable,
                issuance: {
                    ...mockParsedStandard.immutable.issuance,
                    additionalSignaturesRange: [1, 10],
                    allowedSignatureRoles: ['guarantor'],
                },
            },
        };
        rerender(
            <UiModeProvider initialMode="simple">
                <VoucherBasicsForm
                    standards={mockStandardsWithNames}
                    selectedStandardId="var"
                    onStandardChange={() => {}}
                    amount=""
                    onAmountChange={() => {}}
                    validityValue={1}
                    onValidityValueChange={() => {}}
                    validityUnit="Y"
                    onValidityUnitChange={() => {}}
                    nonRedeemable={true}
                    onNonRedeemableChange={() => {}}
                    isLoading={false}
                    errors={{}}
                    standardRef={{ current: null }}
                    amountRef={{ current: null }}
                    parsedStandard={variableStd}
                    requiredSignatures={{ guarantor: 2 }}
                    onRequiredSignaturesChange={onReqChange}
                />
            </UiModeProvider>
        );
        expect(screen.getByTestId('required-signatures-card')).toBeInTheDocument();
        expect(screen.getByTestId('required-sig-count-guarantor')).toHaveTextContent('2');
        fireEvent.click(screen.getByTestId('required-sig-inc-guarantor'));
        expect(onReqChange).toHaveBeenCalledWith({ guarantor: 3 });

        // 4. min == 0 && max > 0 (FreeTaler [0, 12]) -> visible in both Simple and Expert Mode
        const optionalStd: VoucherStandardDefinition = {
            ...mockParsedStandard,
            immutable: {
                ...mockParsedStandard.immutable,
                issuance: {
                    ...mockParsedStandard.immutable.issuance,
                    additionalSignaturesRange: [0, 12],
                    allowedSignatureRoles: ['guarantor'],
                },
            },
        };
        rerender(
            <UiModeProvider initialMode="simple">
                <VoucherBasicsForm
                    standards={mockStandardsWithNames}
                    selectedStandardId="freetaler_v1"
                    onStandardChange={() => {}}
                    amount=""
                    onAmountChange={() => {}}
                    validityValue={1}
                    onValidityValueChange={() => {}}
                    validityUnit="Y"
                    onValidityUnitChange={() => {}}
                    nonRedeemable={true}
                    onNonRedeemableChange={() => {}}
                    isLoading={false}
                    errors={{}}
                    standardRef={{ current: null }}
                    amountRef={{ current: null }}
                    parsedStandard={optionalStd}
                    requiredSignatures={{ guarantor: 0 }}
                    onRequiredSignaturesChange={onReqChange}
                />
            </UiModeProvider>
        );
        expect(screen.getByTestId('required-signatures-card')).toBeInTheDocument();
        expect(screen.getByTestId('required-sig-count-guarantor')).toHaveTextContent('0');
        fireEvent.click(screen.getByTestId('required-sig-inc-guarantor'));
        expect(onReqChange).toHaveBeenCalledWith({ guarantor: 1 });
        onReqChange.mockClear();
        rerender(
            <UiModeProvider initialMode="expert">
                <VoucherBasicsForm
                    standards={mockStandardsWithNames}
                    selectedStandardId="freetaler_v1"
                    onStandardChange={() => {}}
                    amount=""
                    onAmountChange={() => {}}
                    validityValue={1}
                    onValidityValueChange={() => {}}
                    validityUnit="Y"
                    onValidityUnitChange={() => {}}
                    nonRedeemable={true}
                    onNonRedeemableChange={() => {}}
                    isLoading={false}
                    errors={{}}
                    standardRef={{ current: null }}
                    amountRef={{ current: null }}
                    parsedStandard={optionalStd}
                    requiredSignatures={{ guarantor: 0 }}
                    onRequiredSignaturesChange={onReqChange}
                />
            </UiModeProvider>
        );
        expect(screen.queryByTestId('required-signatures-advanced-toggle')).not.toBeInTheDocument();
        expect(screen.getByTestId('required-signatures-card')).toBeInTheDocument();
        expect(screen.getByTestId('required-sig-count-guarantor')).toHaveTextContent('0');
        fireEvent.click(screen.getByTestId('required-sig-inc-guarantor'));
        expect(onReqChange).toHaveBeenCalledWith({ guarantor: 1 });
    });

    it('enforces decrement/lower/upper bounds and multi-role sum capping on steppers', () => {
        const onReqChange = vi.fn();
        const singleRangeStd: VoucherStandardDefinition = {
            ...mockParsedStandard,
            immutable: {
                ...mockParsedStandard.immutable,
                issuance: {
                    ...mockParsedStandard.immutable.issuance,
                    additionalSignaturesRange: [2, 5],
                    allowedSignatureRoles: ['guarantor'],
                },
            },
        };

        const { rerender } = render(
            <UiModeProvider initialMode="simple">
                <VoucherBasicsForm
                    standards={mockStandardsWithNames}
                    selectedStandardId="freetaler_v1"
                    onStandardChange={() => {}}
                    amount=""
                    onAmountChange={() => {}}
                    validityValue={1}
                    onValidityValueChange={() => {}}
                    validityUnit="Y"
                    onValidityUnitChange={() => {}}
                    nonRedeemable={true}
                    onNonRedeemableChange={() => {}}
                    isLoading={false}
                    errors={{}}
                    standardRef={{ current: null }}
                    amountRef={{ current: null }}
                    parsedStandard={singleRangeStd}
                    requiredSignatures={{ guarantor: 2 }}
                    onRequiredSignaturesChange={onReqChange}
                />
            </UiModeProvider>,
        );

        // At lower bound (2 == min): decrement disabled, increment enabled
        expect(screen.getByTestId('required-sig-dec-guarantor')).toBeDisabled();
        expect(screen.getByTestId('required-sig-inc-guarantor')).toBeEnabled();

        // At upper bound (5 == max): increment disabled, decrement enabled & emits 4
        rerender(
            <UiModeProvider initialMode="simple">
                <VoucherBasicsForm
                    standards={mockStandardsWithNames}
                    selectedStandardId="freetaler_v1"
                    onStandardChange={() => {}}
                    amount=""
                    onAmountChange={() => {}}
                    validityValue={1}
                    onValidityValueChange={() => {}}
                    validityUnit="Y"
                    onValidityUnitChange={() => {}}
                    nonRedeemable={true}
                    onNonRedeemableChange={() => {}}
                    isLoading={false}
                    errors={{}}
                    standardRef={{ current: null }}
                    amountRef={{ current: null }}
                    parsedStandard={singleRangeStd}
                    requiredSignatures={{ guarantor: 5 }}
                    onRequiredSignaturesChange={onReqChange}
                />
            </UiModeProvider>,
        );
        expect(screen.getByTestId('required-sig-inc-guarantor')).toBeDisabled();
        expect(screen.getByTestId('required-sig-dec-guarantor')).toBeEnabled();
        fireEvent.click(screen.getByTestId('required-sig-dec-guarantor'));
        expect(onReqChange).toHaveBeenCalledWith({ guarantor: 4 });

        // Multi-role sum cap: guarantor=3 + witness=2 == max 5 locks both increment buttons,
        // while decrementing guarantor keeps witness=2 untouched
        const multiRoleStd: VoucherStandardDefinition = {
            ...mockParsedStandard,
            immutable: {
                ...mockParsedStandard.immutable,
                issuance: {
                    ...mockParsedStandard.immutable.issuance,
                    additionalSignaturesRange: [2, 5],
                    allowedSignatureRoles: ['guarantor', 'witness'],
                },
            },
        };
        onReqChange.mockClear();
        rerender(
            <UiModeProvider initialMode="simple">
                <VoucherBasicsForm
                    standards={mockStandardsWithNames}
                    selectedStandardId="freetaler_v1"
                    onStandardChange={() => {}}
                    amount=""
                    onAmountChange={() => {}}
                    validityValue={1}
                    onValidityValueChange={() => {}}
                    validityUnit="Y"
                    onValidityUnitChange={() => {}}
                    nonRedeemable={true}
                    onNonRedeemableChange={() => {}}
                    isLoading={false}
                    errors={{}}
                    standardRef={{ current: null }}
                    amountRef={{ current: null }}
                    parsedStandard={multiRoleStd}
                    requiredSignatures={{ guarantor: 3, witness: 2 }}
                    onRequiredSignaturesChange={onReqChange}
                />
            </UiModeProvider>,
        );
        expect(screen.getByTestId('required-sig-inc-guarantor')).toBeDisabled();
        expect(screen.getByTestId('required-sig-inc-witness')).toBeDisabled();
        fireEvent.click(screen.getByTestId('required-sig-dec-guarantor'));
        expect(onReqChange).toHaveBeenCalledWith({ guarantor: 2, witness: 2 });
    });

    it('shows starter sync notice only when a starter sync server is selected and online protection is active', () => {
        const regularLockPub = 'aa'.repeat(32);
        const starterLockPub = 'bb'.repeat(32);
        const lockOverview = {
            status: 'ready',
            readyTrustedCount: 2,
            hasOfflineCachedAnchor: false,
            unresolvedIntentsCount: 0,
            pendingRestoreReconciliation: false,
            expectedLockPub: starterLockPub,
            expectedSource: 'live',
            servers: [
                {
                    writeUrl: 'https://regular.example/sync.php',
                    readUrl: 'https://regular.example/d',
                    adminPub: '11'.repeat(32),
                    lockPub: regularLockPub,
                    source: 'public',
                    status: 'ok',
                    trusted: true,
                    allowPowTickets: false,
                    maxRetentionQuarter: 8400,
                    probedAtSecs: 1760000000,
                    error: null,
                },
                {
                    writeUrl: 'https://starter.example/sync.php',
                    readUrl: 'https://starter.example/d',
                    adminPub: '22'.repeat(32),
                    lockPub: starterLockPub,
                    source: 'public',
                    status: 'ok',
                    trusted: true,
                    allowPowTickets: false,
                    maxRetentionQuarter: 8400,
                    probedAtSecs: 1760000000,
                    error: null,
                    isStarterSync: true,
                },
            ],
        };

        // Default auto-selection (selectedLockPub={null}, expectedLockPub=starterLockPub)
        const { rerender } = renderForm({
            lockOverview,
            selectedLockPub: null,
            allowOfflineOnly: false,
        });
        expect(screen.getByTestId('voucher-l2-simple-hint')).toBeInTheDocument();
        expect(screen.getByTestId('voucher-l2-starter-sync-notice')).toBeInTheDocument();

        // Omitted isStarterSync (undefined) hides starter notice
        rerender(
            <UiModeProvider initialMode="simple">
                <VoucherBasicsForm
                    standards={mockStandardsWithNames}
                    selectedStandardId=""
                    onStandardChange={() => {}}
                    amount=""
                    onAmountChange={() => {}}
                    validityValue={1}
                    onValidityValueChange={() => {}}
                    validityUnit="Y"
                    onValidityUnitChange={() => {}}
                    nonRedeemable={false}
                    onNonRedeemableChange={() => {}}
                    isLoading={false}
                    errors={{}}
                    standardRef={{ current: null }}
                    amountRef={{ current: null }}
                    lockOverview={lockOverview}
                    selectedLockPub={regularLockPub}
                    allowOfflineOnly={false}
                />
            </UiModeProvider>,
        );
        expect(screen.queryByTestId('voucher-l2-starter-sync-notice')).not.toBeInTheDocument();

        rerender(
            <UiModeProvider initialMode="simple">
                <VoucherBasicsForm
                    standards={mockStandardsWithNames}
                    selectedStandardId=""
                    onStandardChange={() => {}}
                    amount=""
                    onAmountChange={() => {}}
                    validityValue={1}
                    onValidityValueChange={() => {}}
                    validityUnit="Y"
                    onValidityUnitChange={() => {}}
                    nonRedeemable={false}
                    onNonRedeemableChange={() => {}}
                    isLoading={false}
                    errors={{}}
                    standardRef={{ current: null }}
                    amountRef={{ current: null }}
                    lockOverview={lockOverview}
                    selectedLockPub={starterLockPub}
                    allowOfflineOnly={true}
                />
            </UiModeProvider>,
        );
        expect(screen.queryByTestId('voucher-l2-starter-sync-notice')).not.toBeInTheDocument();
    });

    it('shows offline-only hint, cosigner notice, postbox shortcut button when no postbox is connected, and disabled notary preview inside picker', async () => {
        const onSetupPostbox = vi.fn();
        const cosignedStandard: VoucherStandardDefinition = {
            ...mockParsedStandard,
            immutable: {
                ...mockParsedStandard.immutable,
                issuance: {
                    ...mockParsedStandard.immutable.issuance,
                    additionalSignaturesRange: [1, 2],
                    allowedSignatureRoles: ['guarantor'],
                },
            },
        };

        const { unmount } = renderForm({
            lockOverview: {
                status: 'none',
                readyTrustedCount: 0,
                servers: [],
                hasOfflineCachedAnchor: false,
                expectedSource: 'none',
                unresolvedIntentsCount: 0,
                pendingRestoreReconciliation: false,
            },
            parsedStandard: cosignedStandard,
            onSetupPostbox,
            onAllowOfflineOnlyChange: vi.fn(),
        });

        expect(screen.getByTestId('voucher-offline-only-notice')).toHaveTextContent(/offline voucher|Offline-Gutschein/i);
        expect(screen.getByTestId('voucher-l2-offline-cosigner-hint')).toBeInTheDocument();
        await userEvent.click(screen.getByTestId('voucher-setup-postbox-btn'));
        expect(onSetupPostbox).toHaveBeenCalledTimes(1);
        unmount();

        const serverPub = '11'.repeat(32);
        const { rerender } = renderForm({
            lockOverview: {
                status: 'ready',
                readyTrustedCount: 1,
                expectedLockPub: serverPub,
                expectedSource: 'live',
                servers: [
                    {
                        lockPub: serverPub,
                        writeUrl: 'https://postbox.example/sync.php',
                        readUrl: 'https://postbox.example/d',
                        adminPub: '22'.repeat(32),
                        source: 'public',
                        trusted: true,
                        status: 'ok',
                        allowPowTickets: true,
                        maxRetentionQuarter: 8200,
                        probedAtSecs: 1_760_000_000,
                    },
                ],
                hasOfflineCachedAnchor: false,
                unresolvedIntentsCount: 0,
                pendingRestoreReconciliation: false,
            },
            parsedStandard: cosignedStandard,
            allowOfflineOnly: true,
            onAllowOfflineOnlyChange: vi.fn(),
        });

        expect(screen.queryByTestId('voucher-l2-simple-hint')).not.toBeInTheDocument();
        expect(screen.getByTestId('voucher-l2-manual-offline-hint')).toBeInTheDocument();
        expect(screen.getByTestId('voucher-l2-offline-cosigner-hint')).toBeInTheDocument();

        await userEvent.click(screen.getByTestId('voucher-lock-server-picker-toggle'));
        expect(screen.queryByTestId('lock-server-option-notary-disabled')).not.toBeInTheDocument();

        rerender(
            <UiModeProvider initialMode="simple">
                <VoucherBasicsForm
                    standards={mockStandardsWithNames}
                    selectedStandardId=""
                    onStandardChange={() => {}}
                    amount=""
                    onAmountChange={() => {}}
                    validityValue={1}
                    onValidityValueChange={() => {}}
                    validityUnit="Y"
                    onValidityUnitChange={() => {}}
                    nonRedeemable={false}
                    onNonRedeemableChange={() => {}}
                    isLoading={false}
                    errors={{}}
                    standardRef={{ current: null }}
                    amountRef={{ current: null }}
                    lockOverview={{
                        status: 'ready',
                        readyTrustedCount: 1,
                        expectedLockPub: serverPub,
                        expectedSource: 'live',
                        servers: [
                            {
                                lockPub: serverPub,
                                writeUrl: 'https://postbox.example/sync.php',
                                readUrl: 'https://postbox.example/d',
                                adminPub: '22'.repeat(32),
                                source: 'public',
                                trusted: true,
                                status: 'ok',
                                allowPowTickets: true,
                                maxRetentionQuarter: 8200,
                                probedAtSecs: 1_760_000_000,
                            },
                        ],
                        hasOfflineCachedAnchor: false,
                        unresolvedIntentsCount: 0,
                        pendingRestoreReconciliation: false,
                    }}
                    allowOfflineOnly={false}
                />
            </UiModeProvider>,
        );
        expect(screen.getByTestId('voucher-l2-simple-hint')).toBeInTheDocument();
        expect(screen.queryByTestId('voucher-l2-manual-offline-hint')).not.toBeInTheDocument();
    });

    it('shows calm loading state while lock overview loads and distinguishes unreachable configured postbox from no postbox', () => {
        const onSetupPostbox = vi.fn();
        const { rerender } = renderForm({
            lockOverview: null,
            isLoadingLockOverview: true,
            onSetupPostbox,
            onAllowOfflineOnlyChange: vi.fn(),
        });

        expect(screen.getByTestId('voucher-lock-overview-loading')).toBeInTheDocument();
        expect(screen.queryByTestId('voucher-offline-only-notice')).not.toBeInTheDocument();

        rerender(
            <UiModeProvider initialMode="simple">
                <VoucherBasicsForm
                    standards={mockStandardsWithNames}
                    selectedStandardId=""
                    onStandardChange={() => {}}
                    amount=""
                    onAmountChange={() => {}}
                    validityValue={1}
                    onValidityValueChange={() => {}}
                    validityUnit="Y"
                    onValidityUnitChange={() => {}}
                    nonRedeemable={false}
                    onNonRedeemableChange={() => {}}
                    isLoading={false}
                    errors={{}}
                    standardRef={{ current: null }}
                    amountRef={{ current: null }}
                    onSetupPostbox={onSetupPostbox}
                    onAllowOfflineOnlyChange={vi.fn()}
                    isLoadingLockOverview={false}
                    lockOverview={{
                        status: 'degraded',
                        readyTrustedCount: 0,
                        hasOfflineCachedAnchor: false,
                        expectedSource: 'none',
                        unresolvedIntentsCount: 0,
                        pendingRestoreReconciliation: false,
                        servers: [
                            {
                                lockPub: '11'.repeat(32),
                                adminPub: '22'.repeat(32),
                                writeUrl: 'https://postbox.example/sync.php',
                                readUrl: 'https://postbox.example/d',
                                source: 'public',
                                trusted: true,
                                status: 'unreachable',
                                allowPowTickets: true,
                                maxRetentionQuarter: 8200,
                                probedAtSecs: 1_760_000_000,
                            },
                        ],
                    }}
                />
            </UiModeProvider>,
        );

        const notice = screen.getByTestId('voucher-offline-only-notice');
        expect(notice).toHaveTextContent(/Connected postbox currently unreachable|Verbundenes Online-Postfach derzeit nicht erreichbar/i);
        expect(notice).not.toHaveTextContent(/not connected a postbox|noch kein Online-Postfach/i);
        expect(screen.getByTestId('voucher-setup-postbox-btn')).toHaveTextContent(/Check postbox|Online-Postfach prüfen/i);
    });

    it('distinguishes unverified and no_lock postboxes from unreachable, and allows selecting cached_offline postbox', () => {
        const baseServer = {
            lockPub: '11'.repeat(32),
            adminPub: '22'.repeat(32),
            writeUrl: 'https://postbox.example/sync.php',
            readUrl: 'https://postbox.example/d',
            source: 'public' as const,
            trusted: true,
            allowPowTickets: false,
            maxRetentionQuarter: 8250,
            probedAtSecs: 1_760_000_000,
        };
        const baseProps = {
            standards: mockStandardsWithNames,
            selectedStandardId: 'freetaler_v1',
            onStandardChange: () => {},
            parsedStandard: mockParsedStandard,
            amount: '10',
            onAmountChange: () => {},
            validityValue: 1,
            onValidityValueChange: () => {},
            validityUnit: 'Y' as const,
            onValidityUnitChange: () => {},
            nonRedeemable: false,
            onNonRedeemableChange: () => {},
            isLoading: false,
            errors: {},
            standardRef: { current: null },
            amountRef: { current: null },
            onAllowOfflineOnlyChange: vi.fn(),
            isLoadingLockOverview: false,
        };

        const { rerender } = render(
            <UiModeProvider>
                <VoucherBasicsForm
                    {...baseProps}
                    lockOverview={{
                        status: 'degraded',
                        readyTrustedCount: 0,
                        hasOfflineCachedAnchor: false,
                        expectedSource: 'none',
                        unresolvedIntentsCount: 0,
                        pendingRestoreReconciliation: false,
                        servers: [{ ...baseServer, status: 'unverified' }],
                    }}
                />
            </UiModeProvider>,
        );
        const unverifiedNotice = screen.getByTestId('voucher-offline-only-notice');
        expect(unverifiedNotice).toHaveTextContent(/Online protection not verified|Online-Schutz noch nicht bestätigt/i);
        expect(unverifiedNotice).not.toHaveTextContent(/currently unreachable|derzeit nicht erreichbar/i);

        rerender(
            <UiModeProvider>
                <VoucherBasicsForm
                    {...baseProps}
                    lockOverview={{
                        status: 'degraded',
                        readyTrustedCount: 0,
                        hasOfflineCachedAnchor: false,
                        expectedSource: 'none',
                        unresolvedIntentsCount: 0,
                        pendingRestoreReconciliation: false,
                        servers: [{ ...baseServer, status: 'no_lock' }],
                    }}
                />
            </UiModeProvider>,
        );
        const noLockNotice = screen.getByTestId('voucher-offline-only-notice');
        expect(noLockNotice).toHaveTextContent(/no online protection|ohne Online-Schutz/i);
        expect(noLockNotice).not.toHaveTextContent(/currently unreachable|derzeit nicht erreichbar/i);

        rerender(
            <UiModeProvider>
                <VoucherBasicsForm
                    {...baseProps}
                    selectedLockPub={baseServer.lockPub}
                    lockOverview={{
                        status: 'degraded',
                        readyTrustedCount: 0,
                        hasOfflineCachedAnchor: true,
                        expectedLockPub: baseServer.lockPub,
                        expectedSource: 'cached',
                        unresolvedIntentsCount: 0,
                        pendingRestoreReconciliation: false,
                        servers: [{ ...baseServer, status: 'cached_offline' }],
                    }}
                />
            </UiModeProvider>,
        );
        expect(screen.queryByTestId('voucher-offline-only-notice')).not.toBeInTheDocument();
        expect(screen.getByTestId('voucher-auto-lock-notice')).toHaveTextContent(/postbox\.example/i);
        expect(screen.getByTestId('voucher-l2-cached-offline-hint')).toBeInTheDocument();
    });

    it('auto-expands validity controls even in Simple mode on validity error and shows range hint', () => {
        const boundedStandard: VoucherStandardDefinition = {
            ...mockParsedStandard,
            immutable: {
                ...mockParsedStandard.immutable,
                issuance: {
                    ...mockParsedStandard.immutable.issuance,
                    validityDurationRange: ['P1Y', 'P5Y'],
                    issuanceMinimumValidityDuration: 'P1Y',
                },
            },
        };

        renderForm(
            {
                selectedStandardId: 'freetaler_v1',
                parsedStandard: boundedStandard,
                validityValue: 1,
                validityUnit: 'M',
                errors: { validity: true },
            },
            'simple',
        );

        expect(screen.getByTestId('voucher-validity-input')).toBeInTheDocument();
        expect(screen.getByTestId('voucher-validity-range-hint')).toBeInTheDocument();
        expect(screen.getByTestId('voucher-validity-error')).toBeInTheDocument();
    });
});
