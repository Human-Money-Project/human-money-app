// src/components/__tests__/TransactionHistoryView.test.tsx
import { render, screen, waitFor, fireEvent } from '@testing-library/react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { TransactionHistoryView } from '../TransactionHistoryView';
import {
    parseLocalDateBoundary,
    subtractCalendarMonths,
} from '../useTransactionHistory';
import { UiModeProvider } from '../../../context/UiModeContext';
import { transferService } from '../../../services/transferService';
import { contactService } from '../../../services/contactService';
import { settingsService } from '../../../services/settingsService';
import { AppConfigDto, TransactionRecord, Contact, WalletEvent } from '../../../types';
import { APP_EVENTS } from '../../../utils/appEvents';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { save } from '@tauri-apps/plugin-dialog';
import { writeFile } from '@tauri-apps/plugin-fs';

vi.mock('../../../services/transferService');
vi.mock('../../../services/contactService');
vi.mock('../../../services/settingsService');
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({
    writeText: vi.fn(),
    readText: vi.fn(),
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({
    save: vi.fn(),
}));
vi.mock('@tauri-apps/plugin-fs', () => ({
    writeFile: vi.fn(),
}));

const mockNavigate = vi.fn();
const mockGoBack = vi.fn();

vi.mock('../../../context/NavigationContext', () => ({
    useNavigation: () => ({
        navigate: mockNavigate,
        goBack: mockGoBack,
        appState: { view: 'transaction_history' },
    }),
}));

vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: (key: string, options?: Record<string, unknown>) => {
            if (key === 'error.sync.payloadTooLarge') return 'Payload exceeds sync size limit';
            if (options?.count !== undefined) return `${key}:${options.count}`;
            if (options?.details !== undefined) return `${key}:${options.details}`;
            if (options?.error !== undefined) return `${key}:${options.error}`;
            return key;
        },
        i18n: { language: 'de' },
    }),
}));

const mockRecords: TransactionRecord[] = [
    {
        id: 'tx-1-rec',
        direction: 'received',
        senderId: 'did:key:z6MkhaXG',
        senderProfileName: 'Alice Wonder',
        timestamp: '2026-06-01T12:00:00.000Z',
        summableAmounts: { 'Minuto': '100.00' },
        countableItems: {},
        involvedVouchers: ['v-1'],
        bundleId: 'bundle-alice-1111',
        notes: 'Honig und Apfelsaft',
        bundleData: [1, 2, 3]
    },
    {
        id: 'tx-2-sent',
        direction: 'sent',
        recipientId: 'did:key:z6MkpTHR',
        timestamp: '2026-06-02T15:30:00.000Z',
        summableAmounts: { 'Minuto': '30.00' },
        countableItems: {},
        involvedVouchers: ['v-2'],
        bundleId: 'bundle-bob-2222',
        notes: 'Werkstattmiete Juni',
        bundleData: [4, 5, 6]
    },
    {
        id: 'tx-3-sent-freetaler',
        direction: 'sent',
        recipientId: 'did:key:z6Mkunknown',
        timestamp: '2025-01-01T10:00:00.000Z',
        summableAmounts: { 'FreeTaler': '15.00' },
        countableItems: {},
        involvedVouchers: ['v-3'],
        bundleId: 'bundle-charlie-3333',
        notes: 'Alte Zahlung aus 2025'
    }
];

const mockContacts: Contact[] = [
    {
        did: 'did:key:z6MkpTHR',
        profile: {
            id: 'did:key:z6MkpTHR',
            firstName: 'Bob',
            lastName: 'Baumeister'
        },
        tags: [],
        addedAt: '2026-01-01T00:00:00.000Z',
        trustLevel: 2,
        desiredHops: 3
    }
];

const mockOfflineConfig: AppConfigDto = {
    uiPreferences: {
        uiMode: 'simple',
        lastUsedDirectory: null,
        balanceViewMode: 'spendable',
        marketShowUnknown: true,
        maxStoredCards: 2000,
        marketSendCardOnPayment: false,
        marketSyncEnabled: true,
        marketPollWifiOnly: false,
        mediaAutoLoadMaxHops: 2,
    },
    securityPolicy: {
        sessionTimeoutSeconds: 600,
        privacyDefault: 'ask',
        devModeUnlocked: false,
        autoSyncEnabled: true,
        autoBackupEnabled: false,
        syncBackupEnabled: false,
        backupSyncFolder: null,
        backupProtectionMode: null,
        marketSelectedSyncs: [],
        publicSyncs: [],
    },
    lifecycle: {
        pendingRestoreL2Reconciliation: false,
        backupDirty: false,
        lastBackupAt: null,
        lastSyncBackupAt: null,
    },
};

const mockSyncEnabledConfig: AppConfigDto = {
    ...mockOfflineConfig,
    securityPolicy: {
        ...mockOfflineConfig.securityPolicy,
        publicSyncs: [
            {
                writeUrl: 'https://sync.example',
                readUrl: 'https://sync.example',
                dropPub: 'drop-pub-1',
                accessPubkey: 'acc-pub-1',
                enabled: true,
                authorizedChannels: ['post'],
            },
        ],
    },
};

describe('TransactionHistoryView', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        localStorage.clear();
        vi.mocked(transferService.getHistory).mockResolvedValue([...mockRecords]);
        vi.mocked(transferService.getEventHistory).mockResolvedValue([]);
        vi.mocked(contactService.getContacts).mockResolvedValue([...mockContacts]);
        vi.mocked(contactService.saveContact).mockResolvedValue();
        vi.mocked(settingsService.getConfig).mockResolvedValue(mockSyncEnabledConfig);
    });

    const renderWithMode = (mode: 'simple' | 'expert') => {
        return render(
            <UiModeProvider initialMode={mode}>
                <TransactionHistoryView />
            </UiModeProvider>
        );
    };

    it('renders transaction records cleanly in simple mode without raw receipt hashes or open secondary filters', async () => {
        renderWithMode('simple');

        await waitFor(() => {
            expect(screen.getByText('Bob Baumeister')).toBeInTheDocument();
        });

        expect(screen.getByText('Alice Wonder')).toBeInTheDocument();
        expect(screen.getByText('"Honig und Apfelsaft"')).toBeInTheDocument();
        expect(screen.getByText('"Werkstattmiete Juni"')).toBeInTheDocument();

        // Receipt numbers & secondary filters hidden in simple mode by default
        expect(screen.queryByText('#bundle-a')).not.toBeInTheDocument();
        expect(screen.queryByTestId('history-filters-content')).not.toBeInTheDocument();
        expect(screen.getByTestId('history-filters-toggle')).toBeInTheDocument();
        expect(screen.getByTestId('history-export-csv-btn')).toBeInTheDocument();
    });

    it('renders short receipt numbers in expert mode while keeping filters collapsed by default', async () => {
        renderWithMode('expert');

        await waitFor(() => {
            expect(screen.getByText('Bob Baumeister')).toBeInTheDocument();
        });

        expect(screen.getByText('#bundle-a')).toBeInTheDocument();
        expect(screen.getByText('#bundle-b')).toBeInTheDocument();
        expect(screen.queryByTestId('history-filters-content')).not.toBeInTheDocument();
        fireEvent.click(screen.getByTestId('history-filters-toggle'));
        expect(screen.getByTestId('history-filters-content')).toBeInTheDocument();
    });

    it('toggles transaction details open and closed on row click with full IDs in expert mode', async () => {
        renderWithMode('expert');

        await waitFor(() => {
            expect(screen.getByText('Bob Baumeister')).toBeInTheDocument();
        });

        const getRowToggleFor = (name: string) =>
            screen
                .getByText(name)
                .closest('[data-testid="tx-row-layout"]')
                ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;

        // Initially expanded details not shown
        expect(screen.queryByText('history.txStatus')).not.toBeInTheDocument();

        // Click on Alice's row
        const aliceRow = getRowToggleFor('Alice Wonder');
        expect(aliceRow).toBeInstanceOf(HTMLElement);
        fireEvent.click(aliceRow);

        // Expanded details now visible (bundle ID moved to copyable short # badge; DID stays compact below)
        await waitFor(() => {
            expect(screen.getByText('history.txStatus')).toBeInTheDocument();
            expect(screen.getByTestId('tech-id-value')).toHaveTextContent('did:key:z6MkhaXG');
            expect(screen.queryByText('bundle-alice-1111')).not.toBeInTheDocument();
        });

        // Click on the same row again -> closes it
        fireEvent.click(aliceRow);
        await waitFor(() => {
            expect(screen.queryByText('history.txStatus')).not.toBeInTheDocument();
        });
    });

    it('hides transaction and counterparty IDs in simple mode while keeping compact copyable IDs in expert mode', async () => {
        const { unmount } = renderWithMode('simple');

        await waitFor(() => {
            expect(screen.getByText('Alice Wonder')).toBeInTheDocument();
        });

        // Open Alice's row in simple mode
        const aliceToggle = screen
            .getByText('Alice Wonder')
            .closest('[data-testid="tx-row-layout"]')
            ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
        fireEvent.click(aliceToggle);

        await waitFor(() => {
            expect(screen.getByText('history.txStatus')).toBeInTheDocument();
        });

        // Neither full IDs nor truncated fingerprints nor copy buttons should leak in simple mode
        expect(screen.queryByTestId('tx-short-id-copy')).not.toBeInTheDocument();
        expect(screen.queryByTestId('tech-id-copy')).not.toBeInTheDocument();
        expect(screen.queryByText('bundle-alice-1111')).not.toBeInTheDocument();
        expect(screen.queryByText('did:key:z6MkhaXG')).not.toBeInTheDocument();
        expect(screen.queryByText('did:…haXG')).not.toBeInTheDocument();
        unmount();

        // Expert mode exposes copyable short #ID in header (no lower txId box) and compact counterparty TechId
        renderWithMode('expert');
        const expertRow = (await screen.findByText('Alice Wonder')).closest(
            '[data-testid="tx-row-layout"]',
        ) as HTMLElement;
        const expertToggle = expertRow.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
        const shortIdBtn = expertRow.querySelector('[data-testid="tx-short-id-copy"]') as HTMLElement;
        expect(shortIdBtn).toHaveTextContent('#bundle-a');
        expect(expertToggle).toHaveAttribute('aria-expanded', 'false');

        // Clicking short ID copies full bundle ID WITHOUT expanding the row
        fireEvent.click(shortIdBtn);
        await waitFor(() => {
            expect(writeText).toHaveBeenCalledWith('bundle-alice-1111');
            expect(shortIdBtn).toHaveAttribute('aria-label', 'common.copied');
        });
        expect(expertToggle).toHaveAttribute('aria-expanded', 'false');

        // Failed clipboard write must NOT show fake copied state
        vi.mocked(writeText).mockRejectedValueOnce(new Error('denied'));
        const bobRow = screen.getByText('Bob Baumeister').closest(
            '[data-testid="tx-row-layout"]',
        ) as HTMLElement;
        const bobShortIdBtn = bobRow.querySelector('[data-testid="tx-short-id-copy"]') as HTMLElement;
        fireEvent.click(bobShortIdBtn);
        await waitFor(() => {
            expect(writeText).toHaveBeenCalledWith('bundle-bob-2222');
        });
        expect(bobShortIdBtn).toHaveAttribute('aria-label', 'common.copyId');

        // Expanding shows only the single compact counterparty TechId (no separate txId box)
        fireEvent.click(expertToggle);
        await waitFor(() => {
            expect(screen.getAllByTestId('tech-id-copy')).toHaveLength(1);
        });
        expect(screen.queryByText('history.txId')).not.toBeInTheDocument();
        fireEvent.click(screen.getByTestId('tech-id-copy'));
        expect(writeText).toHaveBeenCalledWith('did:key:z6MkhaXG');
    });

    it('filters transactions by direction (all, inbound, outbound)', async () => {
        renderWithMode('simple');

        await waitFor(() => {
            expect(screen.getByText('Alice Wonder')).toBeInTheDocument();
            expect(screen.getByText('Bob Baumeister')).toBeInTheDocument();
        });

        fireEvent.click(screen.getByTestId('history-filters-toggle'));

        // Filter only received (inbound)
        const inboundBtn = screen.getByText('history.filterInbound');
        fireEvent.click(inboundBtn);

        expect(screen.getByText('Alice Wonder')).toBeInTheDocument();
        expect(screen.queryByText('Bob Baumeister')).not.toBeInTheDocument();

        // Filter only sent (outbound)
        const outboundBtn = screen.getByText('history.filterOutbound');
        fireEvent.click(outboundBtn);

        expect(screen.queryByText('Alice Wonder')).not.toBeInTheDocument();
        expect(screen.getByText('Bob Baumeister')).toBeInTheDocument();

        // Reset to all
        const allBtn = screen.getByText('history.filterAllDirections');
        fireEvent.click(allBtn);

        expect(screen.getByText('Alice Wonder')).toBeInTheDocument();
        expect(screen.getByText('Bob Baumeister')).toBeInTheDocument();
    });

    it('supports custom date range with local day boundaries, badge count, invalid range alert, and full reset', async () => {
        vi.mocked(transferService.getHistory).mockResolvedValueOnce([
            {
                id: 'tx-may',
                bundleId: 'bundle-may',
                timestamp: new Date(2026, 4, 15, 0, 0, 0, 0).toISOString(),
                direction: 'received',
                senderId: 'did:key:zAlice',
                recipientId: 'did:key:zMe',
                senderProfileName: 'Alice Wonder',
                notes: 'Start of May 15',
                summableAmounts: { MIN: 5 },
                countableItems: [],
                involvedSourcesDetails: [],
            },
            {
                id: 'tx-june',
                bundleId: 'bundle-june',
                timestamp: new Date(2026, 5, 20, 23, 59, 59, 500).toISOString(),
                direction: 'sent',
                senderId: 'did:key:zMe',
                recipientId: 'did:key:zBob',
                notes: 'End of June 20',
                summableAmounts: { MIN: 8 },
                countableItems: [],
                involvedSourcesDetails: [],
            },
        ] as unknown as TransactionRecord[]);

        renderWithMode('simple');
        await waitFor(() => {
            expect(screen.getByText('"Start of May 15"')).toBeInTheDocument();
            expect(screen.getByText('"End of June 20"')).toBeInTheDocument();
        });

        fireEvent.click(screen.getByTestId('history-filters-toggle'));
        fireEvent.change(screen.getByTestId('history-period-select'), {
            target: { value: 'custom' },
        });
        // Empty custom range must NOT increment active badge
        expect(screen.queryByTestId('history-filters-badge')).not.toBeInTheDocument();
        expect(screen.getByText('"Start of May 15"')).toBeInTheDocument();
        expect(screen.getByText('"End of June 20"')).toBeInTheDocument();

        // Open-ended "to" boundary includes exact local 23:59:59.500 of selected day
        fireEvent.change(screen.getByTestId('history-date-to'), {
            target: { value: '2026-05-15' },
        });
        expect(screen.getByTestId('history-filters-badge')).toHaveTextContent('1');
        expect(screen.getByText('"Start of May 15"')).toBeInTheDocument();
        expect(screen.queryByText('"End of June 20"')).not.toBeInTheDocument();

        // Invalid range (from > to) surfaces inline alert and hides all rows
        fireEvent.change(screen.getByTestId('history-date-from'), {
            target: { value: '2026-06-25' },
        });
        expect(screen.getByTestId('history-invalid-date-range')).toBeInTheDocument();
        expect(screen.queryByText('"Start of May 15"')).not.toBeInTheDocument();
        expect(screen.queryByText('"End of June 20"')).not.toBeInTheDocument();

        // Reset clears period and custom Von/Bis fields
        fireEvent.click(screen.getByTestId('history-filters-reset'));
        expect(screen.getByTestId('history-period-select')).toHaveValue('all');
        expect(screen.queryByTestId('history-custom-range')).not.toBeInTheDocument();
        expect(screen.queryByTestId('history-filters-badge')).not.toBeInTheDocument();
        expect(screen.getByText('"Start of May 15"')).toBeInTheDocument();
        expect(screen.getByText('"End of June 20"')).toBeInTheDocument();
    });

    it('clamps calendar month subtraction and parses local date boundaries strictly', () => {
        const may31NonLeap = new Date(2026, 4, 31, 15, 30, 0, 0);
        const feb2026 = subtractCalendarMonths(may31NonLeap, 3);
        expect(feb2026.getFullYear()).toBe(2026);
        expect(feb2026.getMonth()).toBe(1);
        expect(feb2026.getDate()).toBe(28);
        expect(feb2026.getHours()).toBe(0);
        expect(feb2026.getMinutes()).toBe(0);

        const may31Leap = new Date(2024, 4, 31, 12, 0, 0, 0);
        const feb2024 = subtractCalendarMonths(may31Leap, 3);
        expect(feb2024.getFullYear()).toBe(2024);
        expect(feb2024.getMonth()).toBe(1);
        expect(feb2024.getDate()).toBe(29);

        const start = parseLocalDateBoundary('2026-05-15', 'start');
        expect(start).not.toBeNull();
        expect(start!.getFullYear()).toBe(2026);
        expect(start!.getMonth()).toBe(4);
        expect(start!.getDate()).toBe(15);
        expect(start!.getHours()).toBe(0);
        expect(start!.getMilliseconds()).toBe(0);

        const end = parseLocalDateBoundary('2026-05-15', 'end');
        expect(end).not.toBeNull();
        expect(end!.getHours()).toBe(23);
        expect(end!.getMinutes()).toBe(59);
        expect(end!.getSeconds()).toBe(59);
        expect(end!.getMilliseconds()).toBe(999);

        expect(parseLocalDateBoundary('2026-02-30', 'start')).toBeNull();
        expect(parseLocalDateBoundary('', 'start')).toBeNull();
    });

    it('filters transactions by search query matching contact name or notes', async () => {
        renderWithMode('simple');

        await waitFor(() => {
            expect(screen.getByText('Alice Wonder')).toBeInTheDocument();
        });

        const searchInput = screen.getByPlaceholderText('history.searchPlaceholder');
        
        // Search by resolved contact name
        fireEvent.change(searchInput, { target: { value: 'Baumeister' } });
        expect(screen.getByText('Bob Baumeister')).toBeInTheDocument();
        expect(screen.queryByText('Alice Wonder')).not.toBeInTheDocument();

        // Search by notes
        fireEvent.change(searchInput, { target: { value: 'Apfelsaft' } });
        expect(screen.getByText('Alice Wonder')).toBeInTheDocument();
        expect(screen.queryByText('Bob Baumeister')).not.toBeInTheDocument();

        // Search by bundle ID
        fireEvent.change(searchInput, { target: { value: 'bundle-bob' } });
        expect(screen.getByText('Bob Baumeister')).toBeInTheDocument();
        expect(screen.queryByText('Alice Wonder')).not.toBeInTheDocument();
    });

    it('shows "+ Als Kontakt speichern" only for unknown counterparties and opens dialog', async () => {
        renderWithMode('simple');

        await waitFor(() => {
            expect(screen.getByText('Alice Wonder')).toBeInTheDocument();
        });

        // 1. Open Bob's row (Bob is already in mockContacts)
        const bobRow = screen
            .getByText('Bob Baumeister')
            .closest('[data-testid="tx-row-layout"]')
            ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
        expect(bobRow).toBeInstanceOf(HTMLElement);
        fireEvent.click(bobRow);

        await waitFor(() => {
            expect(screen.getByText('history.txStatus')).toBeInTheDocument();
        });
        // Bob is known -> no save contact button
        expect(screen.queryByText('history.saveAsContact')).not.toBeInTheDocument();

        // Close Bob's row
        fireEvent.click(bobRow);

        // 2. Open Alice's row (Alice's DID is NOT in mockContacts)
        const aliceRow = screen
            .getByText('Alice Wonder')
            .closest('[data-testid="tx-row-layout"]')
            ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
        expect(aliceRow).toBeInstanceOf(HTMLElement);
        fireEvent.click(aliceRow);

        await waitFor(() => {
            expect(screen.getByText('history.saveAsContact')).toBeInTheDocument();
        });

        // Click save contact -> opens ContactDialog
        fireEvent.click(screen.getByText('history.saveAsContact'));

        await waitFor(() => {
            expect(screen.getByText('contacts.addNewContact')).toBeInTheDocument();
        });
    });

    it('hides the Protokoll tab and per-transaction event log in simple mode while still detecting quarantined status from events', async () => {
        const mockEvents: WalletEvent[] = [
            {
                eventId: 'ev-1',
                localInstanceId: 'v-1',
                voucherId: 'voucher-1',
                timestamp: '2026-06-01T12:00:00.000Z',
                eventType: 'transferReceived',
                bffData: {
                    displayCurrency: 'Minuto',
                    amount: '100.00',
                    isTestVoucher: false,
                    counterpartyId: 'did:key:z6MkhaXG',
                    counterpartyName: 'Alice Wonder',
                },
            },
            {
                eventId: 'ev-q-1',
                localInstanceId: 'v-1',
                voucherId: 'voucher-1',
                timestamp: '2026-06-01T12:01:00.000Z',
                eventType: 'voucherQuarantined',
                bffData: {
                    displayCurrency: 'Minuto',
                    amount: '100.00',
                    isTestVoucher: false,
                },
            },
        ];
        vi.mocked(transferService.getEventHistory).mockResolvedValue(mockEvents);

        renderWithMode('simple');

        await waitFor(() => {
            expect(screen.getByTestId('history-export-csv-btn')).toBeInTheDocument();
        });

        expect(screen.getByText('history.exportCsv')).toBeInTheDocument();
        expect(screen.queryByRole('tablist')).not.toBeInTheDocument();
        expect(screen.queryByTestId('history-tab-events')).not.toBeInTheDocument();

        // Expand transaction row: per-tx event log remains expert-only,
        // while quarantine detection still works in simple mode.
        const aliceToggle = screen
            .getByText('Alice Wonder')
            .closest('[data-testid="tx-row-layout"]')
            ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
        fireEvent.click(aliceToggle);
        await waitFor(() => {
            expect(screen.getByTestId('tx-status-box')).toHaveTextContent(
                'history.statusQuarantined',
            );
        });
        expect(screen.queryByTestId('tx-event-log-toggle')).not.toBeInTheDocument();
    });

    it('renders Protokoll as a separate expert tab defaulting to lifecycle events, hides filters and CSV export there, and keeps per-tx mini log on Zahlungen', async () => {
        const mockEvents: WalletEvent[] = [
            {
                eventId: 'ev-1',
                localInstanceId: 'v-1',
                voucherId: 'voucher-1',
                timestamp: '2026-06-01T12:00:00.000Z',
                eventType: 'transferReceived',
                bffData: {
                    displayCurrency: 'Minuto',
                    amount: '100.00',
                    isTestVoucher: false,
                    counterpartyId: 'did:key:z6MkhaXG',
                    counterpartyName: 'Alice Wonder',
                },
            },
            {
                eventId: 'ev-2',
                localInstanceId: 'v-created-99',
                voucherId: 'voucher-99',
                timestamp: '2026-05-01T09:00:00.000Z',
                eventType: 'voucherCreated',
                bffData: {
                    displayCurrency: 'Minuto',
                    amount: '50.00',
                    isTestVoucher: false,
                },
            },
        ];
        vi.mocked(transferService.getEventHistory).mockResolvedValue(mockEvents);

        renderWithMode('expert');

        // Default tab is Zahlungen; badge reflects lifecycle event count (1, not 2)
        const eventsTab = await screen.findByTestId('history-tab-events');
        expect(screen.getByTestId('history-tab-payments')).toHaveAttribute('aria-selected', 'true');
        expect(screen.getByTestId('history-events-badge')).toHaveTextContent('1');
        expect(screen.getByTestId('history-export-csv-btn')).toBeInTheDocument();
        expect(screen.getByPlaceholderText('history.searchPlaceholder')).toBeInTheDocument();

        // Mini-log inside expanded payment row remains intact on Zahlungen tab
        const aliceToggle = screen
            .getByText('Alice Wonder')
            .closest('[data-testid="tx-row-layout"]')
            ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
        fireEvent.click(aliceToggle);
        const txToggle = await screen.findByTestId('tx-event-log-toggle');
        fireEvent.click(txToggle);
        await waitFor(() => {
            expect(screen.getByTestId('tx-event-log-content')).toHaveTextContent('#v-1');
        });

        // Switch to Protokoll tab: hides search/filter bar & header CSV menu action
        fireEvent.click(eventsTab);
        expect(await screen.findByTestId('history-event-log-panel')).toBeInTheDocument();
        expect(screen.queryByPlaceholderText('history.searchPlaceholder')).not.toBeInTheDocument();
        expect(screen.queryByTestId('history-export-csv-btn')).not.toBeInTheDocument();

        // Default view shows only lifecycle events (no duplicate transferReceived)
        const rowsDefault = screen.getAllByTestId('history-event-log-row');
        expect(rowsDefault).toHaveLength(1);
        expect(rowsDefault[0]).toHaveTextContent('history.eventCreated');
        expect(rowsDefault[0]).toHaveTextContent(/50[.,]00 Minuto/);

        // Clicking lifecycle event preserves events tab return path
        fireEvent.click(rowsDefault[0]);
        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'voucher_details',
            voucherId: 'v-created-99',
            previousView: {
                view: 'transaction_history',
                initialTab: 'events',
            },
        });

        // Toggling "Zahlungen auch anzeigen" reveals transfer events as non-interactive rows
        fireEvent.click(screen.getByTestId('history-event-log-show-transfers'));
        const rowsAll = screen.getAllByTestId('history-event-log-row');
        expect(rowsAll).toHaveLength(2);
        expect(rowsAll[0]).toHaveTextContent('history.eventReceived');
        expect(rowsAll[0].tagName).toBe('DIV');
        expect(rowsAll[1]).toHaveTextContent('history.eventCreated');
        expect(rowsAll[1].tagName).toBe('BUTTON');
    });

    it('triggers CSV export from the header more menu in expert mode', async () => {
        vi.mocked(save).mockResolvedValue('/path/to/kontoauszug.csv');
        vi.mocked(writeFile).mockResolvedValue();

        renderWithMode('expert');

        await waitFor(() => {
            expect(screen.getByText('Alice Wonder')).toBeInTheDocument();
        });

        const exportBtn = screen.getByTestId('history-export-csv-btn');
        fireEvent.click(exportBtn);

        await waitFor(() => {
            expect(save).toHaveBeenCalledWith(expect.objectContaining({
                filters: [{ name: 'CSV (*.csv)', extensions: ['csv'] }]
            }));
            expect(writeFile).toHaveBeenCalled();
            expect(screen.getByText('history.exportCsvSuccess')).toBeInTheDocument();
        });
    });

    it('renders per-currency summary entries even when a currency has only outbound amounts', async () => {
        vi.mocked(transferService.getHistory).mockResolvedValue([
            {
                id: 'tx-in-ft',
                direction: 'received',
                senderId: 'did:key:zBob123456',
                recipientId: 'did:key:zMe',
                timestamp: '2026-11-10T10:00:00Z',
                summableAmounts: { FreeTaler: '10' },
                countableItems: {},
                bundleId: 'bundle-ft-in',
                involvedVouchers: [],
            },
            {
                id: 'tx-out-min',
                direction: 'sent',
                senderId: 'did:key:zMe',
                recipientId: 'did:key:zAlice123456',
                timestamp: '2026-11-11T10:00:00Z',
                summableAmounts: { Minuto: '60' },
                countableItems: {},
                bundleId: 'bundle-min-out',
                involvedVouchers: [],
            },
        ]);

        render(<TransactionHistoryView />);

        await waitFor(() => {
            const summaryLabel = screen.getByText('history.summaryBookings:2');
            const summaryBar = summaryLabel.parentElement?.parentElement;
            expect(summaryBar).toBeInstanceOf(HTMLElement);
            const summaryText = (summaryBar as HTMLElement).textContent ?? '';
            expect(summaryText).toMatch(/\+10[.,]00\s*\/\s*-0[.,]00 FreeTaler/);
            expect(summaryText).toMatch(/\+0[.,]00\s*\/\s*-60[.,]00 Minuto/);
        });
    });

    it('renders empty state CTAs when history is empty, filter-empty hint when filtered out, and surfaces load error when getHistory rejects', async () => {
        vi.mocked(transferService.getHistory).mockResolvedValue([]);

        const { unmount } = renderWithMode('simple');
        expect(await screen.findByText('history.emptyTitle')).toBeInTheDocument();
        expect(screen.getByText('history.emptyDesc')).toBeInTheDocument();
        expect(screen.queryByText('history.noMatchingTx')).not.toBeInTheDocument();

        fireEvent.click(screen.getByRole('button', { name: 'voucher.create' }));
        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'create_voucher',
            previousView: { view: 'transaction_history' },
        });
        unmount();

        // Non-empty history filtered down to zero matches shows noMatchingTx + adjustFilter
        vi.mocked(transferService.getHistory).mockResolvedValue([
            {
                id: 'tx-1',
                direction: 'received',
                senderId: 'did:key:zBob123456',
                recipientId: 'did:key:zMe',
                timestamp: '2026-11-10T10:00:00Z',
                summableAmounts: { Minuto: '10' },
                countableItems: {},
                bundleId: 'bundle-1',
                involvedVouchers: [],
            },
        ]);
        const { unmount: unmountFiltered } = renderWithMode('simple');
        const searchInput = await screen.findByPlaceholderText('history.searchPlaceholder');
        fireEvent.change(searchInput, { target: { value: 'does-not-match-anything' } });
        expect(await screen.findByText('history.noMatchingTx')).toBeInTheDocument();
        expect(screen.getByText('history.adjustFilter')).toBeInTheDocument();
        unmountFiltered();

        vi.mocked(transferService.getHistory).mockRejectedValue(new Error('storage failure'));
        renderWithMode('simple');
        expect(await screen.findByText('history.loadFailed:storage failure')).toBeInTheDocument();
    });

    it('skips writeFile when CSV save dialog is cancelled', async () => {
        vi.mocked(save).mockResolvedValueOnce(null);

        renderWithMode('expert');
        await waitFor(() => {
            expect(screen.getByText('Alice Wonder')).toBeInTheDocument();
        });
        fireEvent.click(screen.getByTestId('history-export-csv-btn'));

        await waitFor(() => {
            expect(save).toHaveBeenCalledTimes(1);
        });
        expect(writeFile).not.toHaveBeenCalled();
    });

    it('shows acknowledged badge and detail timestamp on sent Sync payments once PostDeliveryReceipt was recorded', async () => {
        const ackedTs = 1795600000;
        vi.mocked(transferService.getHistory).mockResolvedValue([
            {
                id: 'tx-sent-acked',
                direction: 'sent',
                senderId: 'did:key:zMe',
                recipientId: 'did:key:z6MkpTHR',
                timestamp: '2026-11-20T10:00:00.000Z',
                summableAmounts: { Minuto: '25.00' },
                countableItems: {},
                involvedVouchers: ['v-1'],
                bundleId: 'bundle-acked-1',
                bundleData: [1, 2, 3],
                acknowledgedAt: ackedTs,
            },
            {
                id: 'tx-sent-pending',
                direction: 'sent',
                senderId: 'did:key:zMe',
                recipientId: 'did:key:z6MkpTHR',
                timestamp: '2026-11-21T10:00:00.000Z',
                summableAmounts: { Minuto: '10.00' },
                countableItems: {},
                involvedVouchers: ['v-2'],
                bundleId: 'bundle-pending-2',
                bundleData: [4, 5, 6],
            },
        ]);
        const { postService } = await import('../../../services/postService');
        const postSummarySpy = vi.spyOn(postService, 'getPostInboxSummary').mockResolvedValueOnce({
            pendingSignRequests: [],
            pendingWotHandshakes: [],
            pendingTolerancePayments: [],
            messageThreads: [],
            unsupportedMessages: [],
            unacknowledgedPayments: ['bundle-pending-2'],
        });

        try {
            renderWithMode('simple');

            expect(await screen.findByTestId('acknowledged-payment-badge')).toHaveTextContent(
                'history.postAcknowledgedBadge',
            );
            expect(screen.getByTestId('unacknowledged-payment-badge')).toHaveTextContent(
                'history.postWaitingForPickup',
            );

            // Expanding the acknowledged row shows sent-acknowledged status, detail notice and hides redeposit CTA
            const ackToggle = screen
                .getByTestId('acknowledged-payment-badge')
                .closest('[data-testid="tx-row-layout"]')
                ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
            fireEvent.click(ackToggle);
            expect(await screen.findByTestId('acknowledged-payment-detail')).toHaveTextContent(
                'history.postAcknowledgedAt',
            );
            expect(screen.getByTestId('tx-status-box')).toHaveTextContent(
                'history.statusSentAcknowledged',
            );
            expect(screen.getByTestId('tx-status-box')).not.toHaveTextContent(
                'history.statusReceivedVerified',
            );
            expect(screen.queryByTestId('history-redeposit-button')).not.toBeInTheDocument();

            // Expanding the unacknowledged row shows redeposit CTA
            const pendingToggle = screen
                .getByTestId('unacknowledged-payment-badge')
                .closest('[data-testid="tx-row-layout"]')
                ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
            fireEvent.click(pendingToggle);
            expect(await screen.findByTestId('history-redeposit-button')).toBeInTheDocument();
        } finally {
            postSummarySpy.mockRestore();
        }
    });

    it('translates backend redeposit error codes into partial warning feedback on history redeposit', async () => {
        vi.mocked(transferService.getHistory).mockResolvedValue([
            {
                id: 'tx-sent-redeposit',
                direction: 'sent',
                senderId: 'did:key:zMe',
                recipientId: 'did:key:z6MkpTHR',
                timestamp: '2026-11-21T10:00:00.000Z',
                summableAmounts: { Minuto: '10.00' },
                countableItems: {},
                involvedVouchers: ['v-2'],
                bundleId: 'bundle-redeposit-err',
                bundleData: [4, 5, 6],
            },
        ]);
        const { postService } = await import('../../../services/postService');
        const postSummarySpy = vi.spyOn(postService, 'getPostInboxSummary').mockResolvedValueOnce({
            pendingSignRequests: [],
            pendingWotHandshakes: [],
            pendingTolerancePayments: [],
            messageThreads: [],
            unsupportedMessages: [],
            unacknowledgedPayments: ['bundle-redeposit-err'],
        });
        const redepositSpy = vi.spyOn(postService, 'depositTransferToPost').mockResolvedValueOnce({
            depositedTo: 1,
            recipientDepositedTo: 1,
            msgId: 'msg-redeposited',
            deferredCount: 0,
            queuedForNextFlush: false,
            errors: ['error.sync.payloadTooLarge'],
        });

        try {
            renderWithMode('simple');
            const badge = await screen.findByTestId('unacknowledged-payment-badge');
            const rowToggle = badge
                .closest('[data-testid="tx-row-layout"]')
                ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
            fireEvent.click(rowToggle);
            fireEvent.click(await screen.findByTestId('history-redeposit-button'));

            expect(
                await screen.findByText(
                    /transfer\.depositedPartialWarning:Payload exceeds sync size limit/,
                ),
            ).toBeInTheDocument();
            expect(screen.queryByText(/error\.sync\.payloadTooLarge/)).not.toBeInTheDocument();
        } finally {
            redepositSpy.mockRestore();
            postSummarySpy.mockRestore();
        }
    });

    it('renders translated redeposit error without partial-warning wrapper when zero deposits succeeded', async () => {
        vi.mocked(transferService.getHistory).mockResolvedValue([
            {
                id: 'tx-sent-redeposit-fail',
                direction: 'sent',
                senderId: 'did:key:zMe',
                recipientId: 'did:key:z6MkpTHR',
                timestamp: '2026-11-21T10:00:00.000Z',
                summableAmounts: { Minuto: '10.00' },
                countableItems: {},
                involvedVouchers: ['v-2'],
                bundleId: 'bundle-redeposit-fail',
                bundleData: [4, 5, 6],
            },
        ]);
        const { postService } = await import('../../../services/postService');
        const postSummarySpy = vi.spyOn(postService, 'getPostInboxSummary').mockResolvedValueOnce({
            pendingSignRequests: [],
            pendingWotHandshakes: [],
            pendingTolerancePayments: [],
            messageThreads: [],
            unsupportedMessages: [],
            unacknowledgedPayments: ['bundle-redeposit-fail'],
        });
        const redepositSpy = vi.spyOn(postService, 'depositTransferToPost').mockResolvedValueOnce({
            depositedTo: 0,
            recipientDepositedTo: 0,
            msgId: 'msg-redeposit-fail',
            deferredCount: 0,
            queuedForNextFlush: false,
            errors: ['error.sync.payloadTooLarge'],
        });

        try {
            renderWithMode('simple');
            const badge = await screen.findByTestId('unacknowledged-payment-badge');
            const rowToggle = badge
                .closest('[data-testid="tx-row-layout"]')
                ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
            fireEvent.click(rowToggle);
            fireEvent.click(await screen.findByTestId('history-redeposit-button'));

            expect(await screen.findByText(/Payload exceeds sync size limit/)).toBeInTheDocument();
            expect(screen.queryByText(/transfer\.depositedPartialWarning/)).not.toBeInTheDocument();
            expect(screen.queryByText(/error\.sync\.payloadTooLarge/)).not.toBeInTheDocument();
        } finally {
            redepositSpy.mockRestore();
            postSummarySpy.mockRestore();
        }
    });

    it('uses stacked mobile row layout (flex-col sm:flex-row) so short contact names do not truncate on 360px', async () => {
        renderWithMode('simple');

        const counterparty = await screen.findByText('Bob Baumeister');
        const rowLayout = counterparty.closest('[data-testid="tx-row-layout"]');
        expect(rowLayout).toHaveClass('flex-col', 'sm:flex-row');
    });

    it('hides history-redeposit-button for offline-only outgoing transfers when neither local nor recipient syncs exist', async () => {
        vi.mocked(transferService.getHistory).mockResolvedValue([
            {
                id: 'tx-sent-offline',
                direction: 'sent',
                senderId: 'did:key:zMe',
                recipientId: 'did:key:z6MkpTHR',
                timestamp: '2026-11-21T10:00:00.000Z',
                summableAmounts: { Minuto: '15.50' },
                countableItems: {},
                involvedVouchers: ['v-1'],
                bundleId: 'bundle-offline-1234',
                bundleData: [4, 5, 6],
            },
        ]);
        vi.mocked(settingsService.getConfig).mockResolvedValue(mockOfflineConfig);
        const { postService } = await import('../../../services/postService');
        const postSummarySpy = vi.spyOn(postService, 'getPostInboxSummary').mockResolvedValueOnce({
            pendingSignRequests: [],
            pendingWotHandshakes: [],
            pendingTolerancePayments: [],
            messageThreads: [],
            unsupportedMessages: [],
            unacknowledgedPayments: [],
        });

        try {
            renderWithMode('simple');
            const bobName = await screen.findByText('Bob Baumeister');
            const rowToggle = bobName
                .closest('[data-testid="tx-row-layout"]')
                ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
            fireEvent.click(rowToggle);
            await waitFor(() => {
                expect(screen.getByText('history.txStatus')).toBeInTheDocument();
            });
            expect(screen.queryByTestId('history-redeposit-button')).not.toBeInTheDocument();
        } finally {
            postSummarySpy.mockRestore();
        }
    });

    it('expands the matching transaction row immediately when initialExpandedId is provided', async () => {
        vi.mocked(transferService.getHistory).mockResolvedValue([
            {
                id: 'tx-expand-1',
                direction: 'received',
                senderId: 'did:key:zAlice',
                recipientId: 'did:key:zMe',
                timestamp: '2026-12-18T10:00:00Z',
                summableAmounts: { Taler: '80' },
                countableItems: {},
                involvedVouchers: ['v-50', 'v-30'],
                bundleId: 'bundle-exp-1',
            },
        ]);

        render(<TransactionHistoryView initialExpandedId="tx-expand-1" />);

        await waitFor(() => {
            expect(screen.getByText('history.txStatus')).toBeInTheDocument();
        });
        const rowButton = screen.getByRole('button', { expanded: true });
        expect(rowButton).toHaveAttribute('aria-expanded', 'true');
    });

    it('resolves initialExpandedId from bundleId, opens clicked voucher details with expanded previousView, and collapses cleanly', async () => {
        vi.mocked(transferService.getHistory).mockResolvedValue([
            {
                id: 'tx-record-99',
                direction: 'received',
                senderId: 'did:key:zAlice',
                recipientId: 'did:key:zMe',
                timestamp: '2026-12-22T10:00:00Z',
                summableAmounts: { 'TEST-Talent': '5' },
                countableItems: {},
                involvedVouchers: ['v-talent-1'],
                bundleId: 'bundle-xyz-99',
                involvedSourcesDetails: [
                    {
                        localInstanceId: 'v-talent-1',
                        voucherId: 'vid-talent-1',
                        standardName: 'FreeTalent',
                        amount: '5',
                        unit: 'Talent',
                        isTestVoucher: true,
                        displayCurrency: 'TEST-Talent',
                        displayStandardName: 'FreeTalent',
                    },
                ],
            },
        ]);

        render(<TransactionHistoryView initialExpandedId="bundle-xyz-99" />);

        await waitFor(() => {
            expect(screen.getByTestId('tx-detail-voucher-row-v-talent-1')).toBeInTheDocument();
        });

        // Clicking an individual voucher row navigates to voucher_details and preserves expanded return target
        fireEvent.click(screen.getByTestId('tx-detail-voucher-row-v-talent-1'));
        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'voucher_details',
            voucherId: 'v-talent-1',
            previousView: {
                view: 'transaction_history',
                initialExpandedId: 'tx-record-99',
            },
        });

        // Clicking the header row collapses cleanly on the first click (not stuck on bundleId)
        const expandedRow = screen.getByRole('button', { expanded: true });
        fireEvent.click(expandedRow);
        await waitFor(() => {
            expect(screen.queryByTestId('tx-detail-voucher-row-v-talent-1')).not.toBeInTheDocument();
        });
    });

    it('shows distinct received status text and links known Von:/An: contacts to address book view mode without toggling row', async () => {
        renderWithMode('simple');

        await waitFor(() => {
            expect(screen.getByText('Bob Baumeister')).toBeInTheDocument();
        });

        // Unknown sender Alice stays plain text (not linked)
        expect(screen.getByText('Alice Wonder').closest('button')).toBeNull();

        // Known recipient Bob is a link button navigating to address_book with initialViewContactDid + return target
        const bobLink = screen.getByTestId('tx-counterparty-link');
        expect(bobLink).toHaveTextContent('Bob Baumeister');
        const bobToggle = bobLink
            .closest('[data-testid="tx-row-layout"]')
            ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
        expect(bobToggle).toHaveAttribute('aria-expanded', 'false');

        fireEvent.click(bobLink);
        expect(mockNavigate).toHaveBeenCalledWith({
            view: 'address_book',
            initialViewContactDid: 'did:key:z6MkpTHR',
            previousView: {
                view: 'transaction_history',
                initialExpandedId: 'tx-2-sent',
            },
        });
        expect(bobToggle).toHaveAttribute('aria-expanded', 'false');

        // Received conflict-free entry shows statusReceivedVerified (never statusSentAcknowledged)
        const aliceToggle = screen
            .getByText('Alice Wonder')
            .closest('[data-testid="tx-row-layout"]')
            ?.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
        fireEvent.click(aliceToggle);
        const statusBox = await screen.findByTestId('tx-status-box');
        expect(statusBox).toHaveTextContent('history.statusReceivedVerified');
        expect(statusBox).not.toHaveTextContent('history.statusSentAcknowledged');
        expect(screen.queryByTestId('acknowledged-payment-detail')).not.toBeInTheDocument();
    });

    it('paginates older events, prevents duplicate parallel loads, deduplicates overlapping eventIds, and preserves older pages on inbox refresh', async () => {
        const makeEvent = (index: number, overrides: Partial<WalletEvent> = {}): WalletEvent => {
            const ts = new Date(Date.UTC(2026, 5, 1, 12, 0, 0) - index * 60_000).toISOString();
            return {
                eventId: `ev-${String(index).padStart(3, '0')}`,
                localInstanceId: `inst-${index}`,
                voucherId: `vid-${index}`,
                timestamp: ts,
                eventType: 'transferReceived',
                bffData: {
                    displayCurrency: 'Minuto',
                    amount: '1.00',
                    isTestVoucher: false,
                    counterpartyName: 'Alice',
                },
                ...overrides,
            };
        };

        const page0 = Array.from({ length: 100 }, (_, i) => makeEvent(i));
        let resolvePage1!: (rows: WalletEvent[]) => void;
        const page1Promise = new Promise<WalletEvent[]>((resolve) => {
            resolvePage1 = resolve;
        });

        vi.mocked(transferService.getEventHistory)
            .mockResolvedValueOnce(page0)
            .mockReturnValueOnce(page1Promise);

        render(
            <UiModeProvider initialMode="expert">
                <TransactionHistoryView initialTab="events" />
            </UiModeProvider>,
        );

        // Initial page has 100 transfers -> shows honest emptyWithMore + load-more button, no exact badge
        expect(await screen.findByTestId('history-event-log-empty')).toHaveTextContent(
            'history.eventLogEmptyWithMore',
        );
        expect(screen.queryByTestId('history-events-badge')).not.toBeInTheDocument();
        const loadMoreBtn = screen.getByTestId('history-event-log-load-more');

        // Rapid double-click must fire only one offset=100 request
        fireEvent.click(loadMoreBtn);
        fireEvent.click(loadMoreBtn);
        expect(transferService.getEventHistory).toHaveBeenCalledTimes(2);
        expect(transferService.getEventHistory).toHaveBeenLastCalledWith(100, 100);

        // Resolve page 1 with one overlapping ID (ev-099) + one older lifecycle event (ev-100)
        resolvePage1([
            makeEvent(99),
            makeEvent(100, { eventType: 'voucherCreated' }),
        ]);

        await waitFor(() => {
            const rows = screen.getAllByTestId('history-event-log-row');
            expect(rows).toHaveLength(1);
            expect(rows[0]).toHaveTextContent('history.eventCreated');
        });
        expect(screen.queryByTestId('history-event-log-load-more')).not.toBeInTheDocument();
        expect(screen.getByTestId('history-events-badge')).toHaveTextContent('1');

        // Background inbox refresh returning 100 events must NOT discard ev-100 or re-enable loadMore
        const refreshPage = Array.from({ length: 100 }, (_, i) => makeEvent(i));
        vi.mocked(transferService.getEventHistory).mockResolvedValueOnce(refreshPage);
        window.dispatchEvent(new Event(APP_EVENTS.POST_INBOX_UPDATED));

        await waitFor(() => {
            expect(transferService.getEventHistory).toHaveBeenCalledTimes(3);
        });
        expect(screen.getAllByTestId('history-event-log-row')).toHaveLength(1);
        expect(screen.queryByTestId('history-event-log-load-more')).not.toBeInTheDocument();

        // Showing transfers verifies ev-099 was deduplicated (101 total, not 102)
        fireEvent.click(screen.getByTestId('history-event-log-show-transfers'));
        expect(screen.getAllByTestId('history-event-log-row')).toHaveLength(101);
    });

    it('isolates event log errors from payments, clears eventsError on successful refresh, and preserves loaded events if loadMore fails', async () => {
        vi.mocked(transferService.getEventHistory).mockRejectedValueOnce(new Error('events boom'));

        const { unmount } = render(
            <UiModeProvider initialMode="expert">
                <TransactionHistoryView />
            </UiModeProvider>,
        );

        // Payments tab still renders normally despite event log failure
        expect(await screen.findByText('Alice Wonder')).toBeInTheDocument();
        fireEvent.click(screen.getByTestId('history-tab-events'));
        expect(await screen.findByTestId('history-event-log-error')).toHaveTextContent(
            'history.eventLogLoadFailed:events boom',
        );
        expect(screen.queryByTestId('history-event-log-empty')).not.toBeInTheDocument();

        // Subsequent successful inbox refresh clears eventsError and shows loaded lifecycle event
        vi.mocked(transferService.getEventHistory).mockResolvedValueOnce([
            {
                eventId: 'ev-recovered',
                localInstanceId: 'v-rec',
                voucherId: 'vid-rec',
                timestamp: '2026-06-02T10:00:00.000Z',
                eventType: 'voucherActivated',
                bffData: { displayCurrency: 'Minuto', amount: '20.00', isTestVoucher: false },
            },
        ]);
        window.dispatchEvent(new Event(APP_EVENTS.POST_INBOX_UPDATED));
        await waitFor(() => {
            expect(screen.queryByTestId('history-event-log-error')).not.toBeInTheDocument();
            expect(screen.getByText('history.eventActivated')).toBeInTheDocument();
        });
        unmount();

        // loadMore failure keeps existing rows and button; getHistory failure still allows Protokoll tab
        const hundredEvents: WalletEvent[] = Array.from({ length: 100 }, (_, i) => ({
            eventId: `ev-p-${i}`,
            localInstanceId: `inst-p-${i}`,
            voucherId: `vid-p-${i}`,
            timestamp: new Date(Date.UTC(2026, 5, 1, 12, 0, 0) - i * 60_000).toISOString(),
            eventType: i === 0 ? 'voucherCreated' : 'transferReceived',
            bffData: { displayCurrency: 'Minuto', amount: '10.00', isTestVoucher: false },
        }));
        vi.mocked(transferService.getHistory).mockRejectedValueOnce(new Error('tx boom'));
        vi.mocked(transferService.getEventHistory)
            .mockResolvedValueOnce(hundredEvents)
            .mockRejectedValueOnce(new Error('page2 boom'));

        render(
            <UiModeProvider initialMode="expert">
                <TransactionHistoryView initialTab="events" />
            </UiModeProvider>,
        );

        expect(await screen.findByText('history.eventCreated')).toBeInTheDocument();
        expect(screen.queryByText('history.loadFailed:tx boom')).not.toBeInTheDocument();
        fireEvent.click(screen.getByTestId('history-event-log-load-more'));
        expect(await screen.findByTestId('history-event-log-load-more-error')).toHaveTextContent(
            'history.eventLogLoadMoreFailed:page2 boom',
        );
        expect(screen.getByText('history.eventCreated')).toBeInTheDocument();
        expect(screen.getByTestId('history-event-log-load-more')).toBeEnabled();
    });

    it('shows offline-check actions for stalled outgoing payments and prioritizes genuine receipt over manual confirm', async () => {
        const { postService } = await import('../../../services/postService');
        const summarySpy = vi.spyOn(postService, 'getPostInboxSummary').mockResolvedValue({
            pendingSignRequests: [],
            pendingWotHandshakes: [],
            messageThreads: [],
            unacknowledgedPayments: [],
            pendingOutgoingPayments: [
                {
                    bundleId: 'bundle-stalled-7d',
                    createdAt: 1_700_000_000,
                    depositedServerCount: 0,
                    expiresAt: 1_700_000_000 + 365 * 86_400,
                    needsOfflineCheck: true,
                    isExpiringSoon: false,
                },
            ],
        });
        const confirmSpy = vi
            .spyOn(postService, 'confirmOutgoingPaymentOfflineReceived')
            .mockResolvedValue(1_700_700_000);

        vi.mocked(transferService.getHistory).mockResolvedValue([
            {
                id: 'tx-stalled-1',
                direction: 'sent',
                senderId: 'did:key:zMe',
                recipientId: 'did:key:zBob',
                timestamp: '2026-12-20T10:00:00Z',
                summableAmounts: { Taler: '10' },
                countableItems: {},
                involvedVouchers: ['v-1'],
                bundleId: 'bundle-stalled-7d',
                bundleData: [1, 2, 3],
            },
            {
                id: 'tx-both-1',
                direction: 'sent',
                senderId: 'did:key:zMe',
                recipientId: 'did:key:zBob',
                timestamp: '2026-12-21T10:00:00Z',
                summableAmounts: { Taler: '5' },
                countableItems: {},
                involvedVouchers: ['v-2'],
                bundleId: 'bundle-both-1',
                notes: 'both-case',
                acknowledgedAt: 1_700_800_000,
                manualReceivedConfirmedAt: 1_700_700_000,
            },
        ]);

        try {
            render(<TransactionHistoryView initialExpandedId="bundle-stalled-7d" />);

            expect(await screen.findByTestId('offline-check-payment-badge')).toBeInTheDocument();
            expect(await screen.findByTestId('history-share-file-button')).toBeInTheDocument();
            const confirmBtn = screen.getByTestId('history-confirm-offline-received-button');
            fireEvent.click(confirmBtn);

            await waitFor(() => {
                expect(confirmSpy).toHaveBeenCalledWith('bundle-stalled-7d', undefined);
            });
            expect(await screen.findByTestId('manual-confirmed-payment-badge')).toBeInTheDocument();
            expect(screen.getByTestId('manual-confirmed-payment-detail')).toBeInTheDocument();

            // Genuine cryptographic receipt must take precedence over manual confirmation (both row badge and expanded detail).
            const bothRow = screen
                .getAllByTestId('tx-row-layout')
                .find((el) => el.textContent?.includes('both-case'));
            expect(bothRow?.textContent).toContain('both-case');
            expect(bothRow!.querySelector('[data-testid="acknowledged-payment-badge"]')).toBeInTheDocument();
            expect(bothRow!.querySelector('[data-testid="manual-confirmed-payment-badge"]')).not.toBeInTheDocument();
            const bothToggle = bothRow!.querySelector('[data-testid="tx-row-toggle"]') as HTMLElement;
            fireEvent.click(bothToggle);
            expect(await screen.findByTestId('acknowledged-payment-detail')).toBeInTheDocument();
            expect(screen.queryByTestId('manual-confirmed-payment-detail')).not.toBeInTheDocument();
        } finally {
            summarySpy.mockRestore();
            confirmSpy.mockRestore();
        }
    });
});
