import { render, screen, waitFor, fireEvent, act } from '@testing-library/react';
import { describe, it, expect, beforeEach, vi, Mock } from 'vitest';
import AddressBook from '../AddressBook';
import { UiModeProvider } from '../../../context/UiModeContext';
import { invoke } from '@tauri-apps/api/core';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { Contact } from '../../../types';
import { rateLimitManager } from '../../../sync/rateLimitManager';

// Mock the Tauri API
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
}));

vi.mock('../../../context/SessionContext', () => {
  const protectAction = vi.fn((action) => action(undefined));
  return {
    useSession: () => ({ protectAction }),
    useOptionalSession: () => ({ protectAction }),
  };
});

const mockNavigate = vi.fn();
const mockNavigateToSettingsSection = vi.fn();
const mockGoBack = vi.fn();
vi.mock('../../../context/NavigationContext', () => ({
  useOptionalNavigation: () => ({
    navigate: mockNavigate,
    navigateToSettingsSection: mockNavigateToSettingsSection,
    goBack: mockGoBack,
  }),
}));

vi.mock('../../../utils/log', () => ({
  logger: {
    info: vi.fn(),
    error: vi.fn(),
  },
}));

vi.mock('../ContactDialog', () => ({
  default: ({
    isOpen,
    onClose,
    onSave,
    existingContact,
    initialDid,
    initialSyncUrls,
    mergedSyncCount,
  }: {
    isOpen: boolean;
    onClose: () => void;
    onSave: (c: Contact) => void;
    existingContact?: Contact | null;
    initialDid?: string;
    initialSyncUrls?: string[];
    mergedSyncCount?: number;
  }) => {
    if (!isOpen) return null;
    return (
      <div
        data-testid="contact-dialog"
        data-edit-did={existingContact?.did ?? initialDid ?? ''}
        data-edit-notes={existingContact?.notes ?? ''}
        data-edit-syncs={JSON.stringify((existingContact?.syncs ?? []).map((s) => s.writeUrl))}
        data-initial-sync-urls={JSON.stringify(initialSyncUrls ?? [])}
        data-merged-sync-count={String(mergedSyncCount ?? 0)}
      >
        <button onClick={() => { onSave({ did: 'did:key:z789', profile: { id: 'did:key:z789', firstName: 'New', lastName: 'Contact' }, tags: [], addedAt: '2024-01-03' }); onClose(); }}>Save</button>
        <button onClick={onClose}>Cancel</button>
      </div>
    );
  },
}));



describe('AddressBook Component', () => {
  const mockContacts: Contact[] = [
    {
      did: 'did:key:z123',
      profile: {
        id: 'did:key:z123',
        firstName: 'John',
        lastName: 'Doe',
      },
      tags: ['friend'],
      addedAt: '2024-01-01',
    },
    {
      did: 'did:key:z456',
      profile: {
        id: 'did:key:z456',
        firstName: 'Jane',
        lastName: 'Smith',
      },
      tags: ['colleague'],
      addedAt: '2024-01-02',
    },
  ];

  const mockOnBack = vi.fn();

  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    rateLimitManager.clearCooldown();
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') {
        return Promise.resolve(mockContacts);
      }
      return Promise.resolve(undefined);
    });
  });

  it('renders address book header and contact list', async () => {
    render(<AddressBook onBack={mockOnBack} />);

    await waitFor(() => {
      expect(screen.queryByRole('heading', { level: 1 })).not.toBeInTheDocument();
      expect(screen.getByRole('button', { name: /Back|Zurück/i })).toBeInTheDocument();
    });

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
      expect(screen.getByText(/Jane Smith/i)).toBeInTheDocument();
    });
  });

  it('triggers onBack when back button in header is clicked', async () => {
    mockOnBack.mockClear();
    render(<AddressBook onBack={mockOnBack} />);

    await waitFor(() => {
      expect(screen.queryByRole('heading', { level: 1 })).not.toBeInTheDocument();
      expect(screen.getByRole('button', { name: /Back|Zurück/i })).toBeInTheDocument();
    });

    const backButton = screen.getByRole('button', { name: /Back|Zurück/i });
    expect(backButton).toBeInTheDocument();
    fireEvent.click(backButton);

    expect(mockOnBack).toHaveBeenCalledTimes(1);
  });

  it('falls back to navigation.goBack when onBack is omitted and back button is clicked', async () => {
    mockGoBack.mockClear();
    render(<AddressBook />);

    await waitFor(() => {
      expect(screen.queryByRole('heading', { level: 1 })).not.toBeInTheDocument();
      expect(screen.getByRole('button', { name: /Back|Zurück/i })).toBeInTheDocument();
    });

    const backButton = screen.getByRole('button', { name: /Back|Zurück/i });
    expect(backButton).toBeInTheDocument();
    fireEvent.click(backButton);

    expect(mockGoBack).toHaveBeenCalledTimes(1);
  });

  it('loads contacts from backend on mount', async () => {
    render(<AddressBook onBack={mockOnBack} />);

    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith('get_contacts');
    });
  });

  it('displays contact tags', async () => {
    render(<AddressBook onBack={mockOnBack} />);

    await waitFor(() => {
      expect(screen.getAllByText(/friend/i)[0]).toBeInTheDocument();
      expect(screen.getAllByText(/colleague/i)[0]).toBeInTheDocument();
    });
  });

  it('calls save_contact via protectAction when saving a contact', async () => {
    render(<AddressBook onBack={mockOnBack} />);
    
    // Wait for initial load
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('get_contacts'));
    (invoke as Mock).mockClear(); // Clear the initial 'get_contacts' call
    
    const addBtn = screen.getByRole('button', { name: /contacts\.addContact|Add Contact|Kontakt hinzufügen/i });
    fireEvent.click(addBtn);

    const otherToggle = await screen.findByTestId('add-contact-other-ways-toggle');
    fireEvent.click(otherToggle);
    const manualBtn = await screen.findByTestId('add-other-manual');
    fireEvent.click(manualBtn);
    
    await screen.findByTestId('contact-dialog');
    const saveBtn = screen.getByRole('button', { name: /Save/i });
    fireEvent.click(saveBtn);
    
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith('save_contact', expect.objectContaining({
        password: undefined,
        contact: expect.objectContaining({ did: 'did:key:z789' })
      }));
    });
    
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith('get_contacts');
    });
  });

  it('calls delete_contact via protectAction when deleting a contact', async () => {
    render(<AddressBook onBack={mockOnBack} />);
    
    // Wait for contacts to load
    await waitFor(() => screen.getByText(/John Doe/i));
    
    // Click delete button for John Doe
    const deleteBtns = screen.getAllByTitle(/Remove Contact/i);
    fireEvent.click(deleteBtns[0]);
    
    // Confirm in modal - Use more specific selector to avoid ambiguity
    const confirmBtn = screen.getByRole('button', { name: /^Delete Contact$/i });
    fireEvent.click(confirmBtn);
    
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith('delete_contact', expect.objectContaining({
        did: 'did:key:z123',
        password: undefined
      }));
    });
  });

  it('displays compact postbox host without redundant has-sync badge or inline status in expert mode', async () => {
    const contactsWithDrops: Contact[] = [
      {
        did: 'did:key:zWithDrop',
        profile: {
          id: 'did:key:zWithDrop',
          firstName: 'Alice',
          lastName: 'DropHost',
        },
        tags: ['partner'],
        addedAt: '2024-01-01',
        syncs: [
          {
            readUrl: 'https://drop.example.com/d-test',
            writeUrl: 'https://drop.example.com/sync.php',
            dropPub: 'DropPubTestKey12345',
            status: 'active',
          },
        ],
      },
    ];

    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') {
        return Promise.resolve(contactsWithDrops);
      }
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="expert">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText(/Alice DropHost/i)).toBeInTheDocument();
    });

    const syncContainer = screen.getByTestId('contact-has-sync-badge');
    expect(syncContainer).toBeInTheDocument();
    expect(screen.queryByText(/Hat Online-Postfach|Has Postbox/i)).not.toBeInTheDocument();
    expect(screen.getByText('drop.example.com')).toBeInTheDocument();
    expect(syncContainer.textContent).not.toMatch(/Bereit zum Abgleich|Sync available/i);
    const chip = screen.getByText('drop.example.com').closest('span[title]');
    expect(chip).toHaveAttribute('title', expect.stringMatching(/Bereit zum Abgleich|Sync available/i));
  });

  it('triggers market sync via drops and shows feedback message', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') {
        return Promise.resolve(mockContacts);
      }
      if (cmd === 'sync_market_channels') {
        return Promise.resolve({
          status: 'completed',
          uploadedTo: 1,
          polledSyncs: 2,
          decryptedSlots: 3,
          importedCards: 2,
          importedWotLists: 1,
          errors: [],
        });
      }
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    fireEvent.click(screen.getByTestId('page-header-more-actions'));
    const syncBtn = await screen.findByTestId('sync-services-button');
    expect(syncBtn).toBeInTheDocument();
    fireEvent.click(syncBtn);

    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith('sync_market_channels', {
        forceUpload: true,
        isWifi: true,
      });
    });
  });

  it('adaptive trust network banner defaults to collapsed when rated contacts exist, expands on toggle', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_wot_summary') {
        return Promise.resolve({
          ratedContactsCount: 3,
          verifiedHumansCount: 1,
          closeConfidantsCount: 2,
          importedPeerListsCount: 1,
          ownListVersion: 1,
          ownListMaxHops: 3,
        });
      }
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="expert">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    // In compact mode, expanded options should not be visible initially
    expect(screen.queryByTestId('expanded-network-options')).not.toBeInTheDocument();
    // Expert mode must stay compact behind the more-actions menu without inline button flood
    expect(screen.queryByTestId('toggle-network-options-button')).not.toBeInTheDocument();

    // Open header more menu and check toggle button
    fireEvent.click(screen.getByTestId('page-header-more-actions'));
    const toggleBtn = screen.getByTestId('toggle-network-options-button');
    expect(toggleBtn).toBeInTheDocument();
    expect(toggleBtn).toHaveTextContent(/Netzwerk & Reichweite|Network & Reach|Netzwerk-Optionen anpassen|Customize Network Options/i);
    // Duplicate guardian buttons must no longer clutter the Contacts header menu
    expect(screen.queryByTestId('manage-guardians-btn')).not.toBeInTheDocument();
    expect(screen.queryByTestId('open-guardian-release-btn')).not.toBeInTheDocument();

    // Expand options
    fireEvent.click(toggleBtn);
    expect(screen.getByTestId('expanded-network-options')).toBeInTheDocument();
    expect(screen.getByTestId('preset-option-medium')).toBeInTheDocument();

    // Collapse options again via header menu
    fireEvent.click(screen.getByTestId('page-header-more-actions'));
    fireEvent.click(screen.getByTestId('toggle-network-options-button'));
    expect(screen.queryByTestId('expanded-network-options')).not.toBeInTheDocument();
  });

  it('adaptive trust network banner shows slim status bar and allows opening network options modal', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_wot_summary') {
        return Promise.resolve({
          ratedContactsCount: 0,
          verifiedHumansCount: 0,
          closeConfidantsCount: 0,
          importedPeerListsCount: 0,
          ownListVersion: 1,
          ownListMaxHops: 3,
        });
      }
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    // Options start closed in slim status bar mode
    expect(screen.queryByTestId('expanded-network-options')).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId('page-header-more-actions'));
    const toggleBtn = await screen.findByTestId('toggle-network-options-button');
    fireEvent.click(toggleBtn);
    expect(screen.getByTestId('expanded-network-options')).toBeInTheDocument();
    expect(screen.getByTestId('preset-option-near')).toBeInTheDocument();
    expect(screen.getByTestId('preset-option-medium')).toBeInTheDocument();
    expect(screen.getByTestId('preset-option-far')).toBeInTheDocument();
    expect(screen.queryByTestId('trust-list-menu-button')).not.toBeInTheDocument();
  });

  it('displays sync service recommendation card when no sync service is connected and navigates to sync settings on click', async () => {
    mockNavigateToSettingsSection.mockClear();
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_sync_overview_status') {
        return Promise.resolve({
          connectedCount: 0,
          friendSyncs: 0,
          publicSyncs: 0,
          hasOwnSync: false,
          lastSyncAt: null,
        });
      }
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="expert">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    // Open network options panel via header menu
    fireEvent.click(screen.getByTestId('page-header-more-actions'));
    const toggleBtn = screen.getByTestId('toggle-network-options-button');
    fireEvent.click(toggleBtn);

    await waitFor(() => {
      expect(screen.getByTestId('sync-service-recommendation')).toBeInTheDocument();
    });

    expect(screen.getByText(/Verbinde ein Online-Postfach|Connect a postbox/i)).toBeInTheDocument();

    // Click connect button
    const connectBtn = screen.getByRole('button', { name: /Online-Postfach verbinden|Connect Postbox/i });
    fireEvent.click(connectBtn);

    expect(mockNavigateToSettingsSection).toHaveBeenCalledWith('sync');
  });

  it('hides sync service recommendation card when a sync service is connected', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_sync_overview_status') {
        return Promise.resolve({
          connectedCount: 1,
          friendSyncs: 1,
          publicSyncs: 0,
          hasOwnSync: false,
          ownSyncSoftWarning: false,
          lastSyncAt: 12345678,
        });
      }
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="expert">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    // Open options panel via header menu
    fireEvent.click(screen.getByTestId('page-header-more-actions'));
    const toggleBtn = screen.getByTestId('toggle-network-options-button');
    fireEvent.click(toggleBtn);

    expect(screen.queryByTestId('sync-service-recommendation')).not.toBeInTheDocument();
  });

  it('displays configured drops with passive health status badges', async () => {
    const contactsWithHealthDrops: Contact[] = [
      {
        did: 'did:key:zHealth',
        profile: {
          id: 'did:key:zHealth',
          firstName: 'Charlie',
          lastName: 'HealthTester',
        },
        tags: [],
        addedAt: '2024-01-01',
        syncs: [
          {
            readUrl: 'https://healthy.example.com/sync.php',
            writeUrl: 'https://healthy.example.com/sync.php',
            dropPub: 'HealthyPub123',
            lastSeenAt: 1700000000,
            failCount: 0,
          },
          {
            readUrl: 'https://failing.example.com/sync.php',
            writeUrl: 'https://failing.example.com/sync.php',
            dropPub: 'FailingPub456',
            lastErrorAt: 1700000050,
            failCount: 3,
          },
        ],
      },
    ];

    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(contactsWithHealthDrops);
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="expert">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText(/Charlie HealthTester/i)).toBeInTheDocument();
    });

    const badgeContainer = screen.getByTestId('contact-has-sync-badge');
    expect(badgeContainer).toBeInTheDocument();
    expect(screen.getByText(/healthy\.example\.com/i)).toBeInTheDocument();
    expect(screen.getByText(/failing\.example\.com/i)).toBeInTheDocument();
  });

  it('displays error feedback when syncMarketChannels returns HTTP 429 error', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'sync_market_channels') {
        return Promise.resolve({
          status: 'completed',
          uploadedTo: 0,
          polledSyncs: 1,
          decryptedSlots: 0,
          importedCards: 0,
          importedWotLists: 0,
          errors: ['HTTP 429: Too Many Requests from sync.example.com'],
        });
      }
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="expert">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    fireEvent.click(screen.getByTestId('page-header-more-actions'));
    const syncBtn = screen.getByRole('button', { name: /contacts\.syncServicesButton|Über Online-Postfächer synchronisieren|Sync via postboxes/i });
    fireEvent.click(syncBtn);

    await waitFor(() => {
      expect(screen.getByText(/Rate-Limit erreicht \(HTTP 429\)/i)).toBeInTheDocument();
    });

    fireEvent.click(screen.getByTestId('page-header-more-actions'));
    const cooledSyncBtn = screen.getByTestId('sync-services-button');
    expect(cooledSyncBtn).toBeDisabled();
    expect(cooledSyncBtn).toHaveAttribute('aria-label', expect.stringMatching(/warten|wait/i));
    expect(cooledSyncBtn).toHaveTextContent(/60s/);
  });

  it('displays warning feedback when syncing with no sync services configured', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_sync_overview_status') {
        return Promise.resolve({
          connectedCount: 0,
          pendingCount: 0,
          friendSyncs: 0,
          publicSyncs: 0,
          lastSyncAt: null,
        });
      }
      if (cmd === 'sync_market_channels') {
        return Promise.resolve({
          status: 'completed',
          uploadedTo: 0,
          polledSyncs: 0,
          decryptedSlots: 0,
          importedCards: 0,
          importedWotLists: 0,
          errors: [],
        });
      }
      if (cmd === 'sync_post_channels') {
        return Promise.resolve({
          uploadedTo: 0,
          polledSyncs: 0,
          importedPayments: 0,
          importedReceipts: 0,
          importedSignatures: 0,
          newSignRequests: 0,
          newWotHandshakes: 0,
          newInquiries: 0,
          newInquiryMessages: 0,
          prunedBoxes: 0,
          errors: [],
        });
      }
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="expert">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    fireEvent.click(screen.getByTestId('page-header-more-actions'));
    const syncBtn = screen.getByRole('button', { name: /contacts\.syncServicesButton|Über Online-Postfächer synchronisieren|Sync via postboxes/i });
    fireEvent.click(syncBtn);

    await waitFor(() => {
      expect(screen.getByText(/Kein Online-Postfach eingerichtet|No postbox configured/i)).toBeInTheDocument();
      expect(screen.queryByText(/Online-Postfächer synchronisiert: 0|Postboxes synchronized: 0/i)).not.toBeInTheDocument();
    });

    const connectBtn = screen.getAllByRole('button', { name: /Online-Postfach verbinden|Connect postbox/i })[0];
    fireEvent.click(connectBtn);
    expect(mockNavigateToSettingsSection).toHaveBeenCalledWith('sync');
  });

  it('removes duplicate my-quick-contact-button and opens send_vouchers from always-visible pay button on contact cards', async () => {
    render(<AddressBook onBack={mockOnBack} />);

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    expect(screen.queryByTestId('my-quick-contact-button')).not.toBeInTheDocument();

    const payBtn = screen.getByTestId('pay-contact-did:key:z123');
    expect(payBtn).toBeInTheDocument();
    fireEvent.click(payBtn);

    expect(mockNavigate).toHaveBeenCalledWith({
      view: 'send_vouchers',
      initialRecipientId: 'did:key:z123',
    });
  });

  it('keeps pay button visible in Expert mode without single-contact .wot share button', async () => {
    render(
      <UiModeProvider initialMode="expert">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    expect(screen.getByTestId('pay-contact-did:key:z123')).toBeInTheDocument();
    expect(screen.queryByTestId('my-quick-contact-button')).not.toBeInTheDocument();
    expect(writeText).not.toHaveBeenCalled();
  });

  it('hides sync badges and extra tags on contact cards in Simple mode and renders smart Add Contact modal', async () => {
    const multiTagContact: Contact[] = [
      {
        did: 'did:key:zSimple1',
        profile: { id: 'did:key:zSimple1', firstName: 'Clara', lastName: 'Simple' },
        tags: ['firstTag', 'secondTag'],
        addedAt: '2024-01-01',
        syncs: [{ readUrl: 'https://s.example/d', writeUrl: 'https://s.example/s', dropPub: 'PubS' }],
      },
    ];
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(multiTagContact);
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);
    await waitFor(() => {
      expect(screen.getByText(/Clara Simple/i)).toBeInTheDocument();
    });

    expect(screen.getAllByText('firstTag').some((el) => el.tagName === 'SPAN')).toBe(true);
    expect(screen.getAllByText('secondTag').some((el) => el.tagName === 'SPAN')).toBe(false);
    expect(screen.queryByTestId('contact-has-sync-badge')).not.toBeInTheDocument();

    const addBtn = screen.getByRole('button', { name: /contacts\.addContact|Add Contact|Kontakt hinzufügen/i });
    fireEvent.click(addBtn);
    expect(await screen.findByTestId('smart-add-contact-panel')).toBeInTheDocument();
    expect(screen.queryByTestId('add-contact-tiles')).not.toBeInTheDocument();
  });

  it('renders 4-tile Add Contact modal when clicking primary button (Expert mode)', async () => {
    render(
      <UiModeProvider initialMode="expert">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    const addBtn = screen.getByRole('button', { name: /contacts\.addContact|Add Contact|Kontakt hinzufügen/i });
    fireEvent.click(addBtn);

    expect(await screen.findByTestId('add-contact-tiles')).toBeInTheDocument();
    expect(screen.getByTestId('add-tile-qr')).toBeInTheDocument();
    expect(screen.getByTestId('add-tile-clipboard')).toBeInTheDocument();
    expect(screen.getByTestId('add-tile-file')).toBeInTheDocument();
    expect(screen.getByTestId('add-tile-manual')).toBeInTheDocument();
  });

  it('displays 3-tier reach presets in simple mode and custom granular controls in expert mode', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_wot_summary') {
        return Promise.resolve({
          ratedContactsCount: 3,
          verifiedHumansCount: 1,
          closeConfidantsCount: 2,
          importedPeerListsCount: 1,
          ownListVersion: 1,
          ownListMaxHops: 2,
        });
      }
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="expert">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    fireEvent.click(screen.getByTestId('page-header-more-actions'));
    const toggleBtn = screen.getByTestId('toggle-network-options-button');
    fireEvent.click(toggleBtn);

    expect(screen.getByTestId('expanded-network-options')).toBeInTheDocument();
    expect(screen.getByTestId('reach-selector-wot')).toBeInTheDocument();
    expect(screen.getByTestId('reach-reciprocal-hint')).toBeInTheDocument();
    expect(screen.getByTestId('preset-option-near')).toBeInTheDocument();
    expect(screen.getByTestId('preset-option-medium')).toBeInTheDocument();
    expect(screen.getByTestId('preset-option-far')).toBeInTheDocument();
    expect(screen.getByTestId('trust-list-menu-button')).toBeInTheDocument();
  });

  it('separates empty states: no contacts vs search without match', async () => {
    // 1. Completely empty contacts
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve([]);
      return Promise.resolve(undefined);
    });

    const { unmount } = render(<AddressBook onBack={mockOnBack} />);

    await waitFor(() => {
      expect(screen.getByRole('heading', { name: /contacts\.emptyNoContactsTitle|No contacts yet|Noch keine Kontakte/i })).toBeInTheDocument();
    });
    expect(screen.getByText(/Füge die erste Person hinzu, der du vertraust|Add the first person you trust/i)).toBeInTheDocument();
    unmount();

    // 2. Contacts exist, but filter/search has no match
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });

    const searchInput = screen.getByPlaceholderText(/search/i);
    fireEvent.change(searchInput, { target: { value: 'NonExistentPersonXYZ' } });

    await waitFor(() => {
      expect(screen.getByRole('heading', { name: /contacts\.emptyNoMatchesTitle|No matches|Keine Treffer/i })).toBeInTheDocument();
      expect(screen.getByText(/Keine Treffer für „NonExistentPersonXYZ“|No matches for “NonExistentPersonXYZ”/i)).toBeInTheDocument();
    });

    const resetBtn = screen.getByRole('button', { name: /contacts\.resetFilterBtn|Reset filter|Filter zurücksetzen/i });
    expect(resetBtn).toBeInTheDocument();
    fireEvent.click(resetBtn);

    await waitFor(() => {
      expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
    });
  });

  it('displays incoming handshakes with counter badge, toggle button, and human phrasing', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_post_inbox_summary') {
        return Promise.resolve({
          pendingWotHandshakes: [
            {
              msgId: 'msg-123',
              senderDid: 'did:key:zAlice999',
              senderName: 'Alice Wunder',
              proposedLevel: 2,
              replyRequested: true,
              receivedAt: 1700000000,
            },
          ],
        });
      }
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);

    await waitFor(() => {
      expect(screen.getByTestId('pending-handshakes-section')).toBeInTheDocument();
    });

    expect(screen.getByText(/Incoming Trust Confirmations|Eingehende Vertrauensbestätigungen|contacts\.incomingHandshakesTitle/i)).toBeInTheDocument();
    expect(screen.getByText(/1 Kontakt möchte dich|1 contact would like to add you/i)).toBeInTheDocument();

    const toggleBtn = screen.getByTestId('toggle-handshakes-button');
    expect(toggleBtn).toHaveTextContent(/contacts\.hideHandshakesBtn|Hide|Ausblenden/i);

    expect(screen.getByText(/Alice Wunder möchte euch gegenseitig als vertraut eintragen|Alice Wunder would like to add each other as trusted contacts/i)).toBeInTheDocument();
    expect(screen.getByTestId('handshake-item-msg-123')).toBeInTheDocument();

    fireEvent.click(toggleBtn);
    expect(toggleBtn).toHaveTextContent(/contacts\.viewHandshakesBtn|View|Ansehen/i);
    expect(screen.queryByTestId('handshake-item-msg-123')).not.toBeInTheDocument();

    fireEvent.click(toggleBtn);
    await waitFor(() => {
      expect(screen.getByTestId('handshake-item-msg-123')).toBeInTheDocument();
    });
  });

  it('S10-X4: surfaces silent WoT sync imports from PoST in sync feedback count and suppresses up-to-date toast', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_sync_overview_status') {
        return Promise.resolve({
          connectedCount: 1,
          hosts: ['sync.example'],
          isBackingUp: false,
          lastBackupSuccessAt: null,
          pendingActionsCount: 0,
        });
      }
      if (cmd === 'sync_market_channels') {
        return Promise.resolve({
          uploadedTo: 0,
          polledSyncs: 1,
          importedCards: 0,
          importedWotLists: 0,
          errors: [],
        });
      }
      if (cmd === 'sync_post_channels') {
        return Promise.resolve({
          uploadedTo: 0,
          polledSyncs: 1,
          importedPayments: 0,
          importedReceipts: 0,
          importedSignatures: 0,
          newSignRequests: 0,
          newWotHandshakes: 0,
          importedWotLists: 1,
          newInquiries: 0,
          newInquiryMessages: 0,
          prunedBoxes: 0,
          errors: [],
        });
      }
      return Promise.resolve(undefined);
    });

    const toasts: Array<{ message: string; variant?: string }> = [];
    const onToast = (e: Event) => {
      toasts.push((e as CustomEvent<{ message: string; variant?: string }>).detail);
    };
    window.addEventListener('humoco:transient-sync-toast', onToast);

    try {
      render(
        <UiModeProvider initialMode="expert">
          <AddressBook onBack={mockOnBack} />
        </UiModeProvider>
      );

      await waitFor(() => {
        expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
      });

      fireEvent.click(screen.getByTestId('page-header-more-actions'));
      const syncBtn = screen.getByRole('button', {
        name: /contacts\.syncServicesButton|Über Online-Postfächer synchronisieren|Sync via postboxes/i,
      });
      fireEvent.click(syncBtn);

      await waitFor(() => {
        expect(screen.getByText(/1 trust list\(s\)|1 Vertrauensliste\(n\)/i)).toBeInTheDocument();
      });
      expect(toasts).toHaveLength(0);
    } finally {
      window.removeEventListener('humoco:transient-sync-toast', onToast);
    }
  });

  it('canceling contact deletion closes confirmation dialog without calling delete_contact', async () => {
    render(<AddressBook onBack={mockOnBack} />);
    await waitFor(() => screen.getByText(/John Doe/i));

    const deleteBtns = screen.getAllByTitle(/Remove Contact/i);
    fireEvent.click(deleteBtns[0]);
    expect(screen.getByRole('button', { name: /^Delete Contact$/i })).toBeInTheDocument();

    const cancelBtn = screen.getByRole('button', { name: /common\.cancel|Cancel|Abbrechen/i });
    fireEvent.click(cancelBtn);

    expect(screen.queryByRole('button', { name: /^Delete Contact$/i })).not.toBeInTheDocument();
    expect(invoke).not.toHaveBeenCalledWith('delete_contact', expect.anything());
  });

  it('surfaces error feedback when delete_contact rejects and keeps contacts visible', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'delete_contact') return Promise.reject(new Error('delete permission denied'));
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);
    await waitFor(() => screen.getByText(/John Doe/i));

    const deleteBtns = screen.getAllByTitle(/Remove Contact/i);
    fireEvent.click(deleteBtns[0]);
    fireEvent.click(screen.getByRole('button', { name: /^Delete Contact$/i }));

    await waitFor(() => {
      expect(screen.getByText(/delete permission denied/i)).toBeInTheDocument();
    });
    expect(screen.getByText(/John Doe/i)).toBeInTheDocument();
  });

  it('renders trust circle size and calm mini-graphic from WoT summary', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_wot_summary') {
        return Promise.resolve({
          ratedContactsCount: 2,
          verifiedHumansCount: 0,
          closeConfidantsCount: 1,
          friendsCount: 1,
          acquaintancesCount: 0,
          extendedReachableCount: 5,
          reachableNetworkCount: 7,
          importedPeerListsCount: 2,
          ownListVersion: 1,
          ownListMaxHops: 2,
          providerFiltersCount: 0,
        });
      }
      return Promise.resolve(undefined);
    });

    mockNavigate.mockClear();
    render(<AddressBook onBack={mockOnBack} />);

    const pill = await screen.findByTestId('wot-trust-circle-compact');
    expect(pill).toBeInTheDocument();
    expect(screen.getByTestId('wot-trust-circle-total')).toHaveTextContent(/7/);
    expect(pill).not.toHaveAttribute('aria-expanded');
    expect(pill).toHaveAttribute('title', expect.stringMatching(/2.*\+5/));
    expect(screen.queryByTestId('wot-mini-graphic')).not.toBeInTheDocument();
    expect(screen.queryByTestId('wot-trust-circle-direct')).not.toBeInTheDocument();

    fireEvent.click(pill);
    expect(mockNavigate).toHaveBeenCalledWith({
      view: 'network_atlas',
      previousView: { view: 'address_book' },
    });
    expect(screen.queryByTestId('wot-trust-circle-details')).not.toBeInTheDocument();
    expect(screen.queryByTestId('wot-trust-circle-hop2')).not.toBeInTheDocument();
    expect(screen.queryByTestId('wot-trust-circle-hop3')).not.toBeInTheDocument();
    expect(screen.queryByTestId('wot-trust-circle-extended')).not.toBeInTheDocument();
  });

  it('shows total reachable count with 3-tier tooltip and navigates straight to Network Atlas', async () => {
    mockNavigate.mockClear();
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_wot_summary') {
        return Promise.resolve({
          ratedContactsCount: 3,
          verifiedHumansCount: 0,
          closeConfidantsCount: 1,
          friendsCount: 2,
          acquaintancesCount: 0,
          extendedReachableCount: 11,
          friendsOfFriendsCount: 7,
          furtherReachableCount: 4,
          reachableNetworkCount: 14,
          importedPeerListsCount: 3,
          ownListVersion: 1,
          ownListMaxHops: 3,
          providerFiltersCount: 0,
        });
      }
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);

    const pill = await screen.findByTestId('wot-trust-circle-compact');
    expect(screen.getByTestId('wot-trust-circle-total')).toHaveTextContent(/14/);
    expect(pill).toHaveAttribute('title', expect.stringMatching(/3.*\+7.*\+4/));
    expect(screen.queryByTestId('wot-trust-circle-direct')).not.toBeInTheDocument();

    fireEvent.click(pill);
    expect(mockNavigate).toHaveBeenCalledWith({
      view: 'network_atlas',
      previousView: { view: 'address_book' },
    });
    expect(screen.queryByTestId('wot-trust-circle-details')).not.toBeInTheDocument();
    expect(screen.queryByTestId('wot-trust-circle-hop2')).not.toBeInTheDocument();
    expect(screen.queryByTestId('wot-trust-circle-hop3')).not.toBeInTheDocument();
    expect(screen.queryByTestId('wot-trust-circle-extended')).not.toBeInTheDocument();
  });

  it('shows business card jump button for contacts with known cards and navigates to marketplace', async () => {
    mockNavigate.mockClear();
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_known_card_names') {
        return Promise.resolve([
          {
            did: 'did:key:z123',
            canonicalDid: 'did:key:z123',
            displayName: 'John Card',
            pictureUrl: null,
            activeAdsCount: 2,
          },
        ]);
      }
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);

    const cardBtn = await screen.findByTestId('open-contact-card-did:key:z123');
    expect(cardBtn).toHaveTextContent('2');
    fireEvent.click(cardBtn);

    expect(mockNavigate).toHaveBeenCalledWith({
      view: 'marketplace',
      selectedDid: 'did:key:z123',
    });
  });

  it('shows clickable unrated warning indicators for unrated external contacts, omits them for rated contacts, and keeps pending handshakes expanded', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') {
        return Promise.resolve([
          {
            did: 'did:key:zExternalUnrated',
            profile: { id: 'did:key:zExternalUnrated', firstName: 'Unrated', lastName: 'Person' },
            tags: [],
            addedAt: '2026-01-01',
            trustLevel: null,
          },
          {
            did: 'did:key:zExternalRated',
            profile: { id: 'did:key:zExternalRated', firstName: 'Rated', lastName: 'Friend' },
            tags: [],
            addedAt: '2026-01-01',
            trustLevel: 2,
          },
        ]);
      }
      if (cmd === 'get_post_inbox_summary') {
        return Promise.resolve({
          pendingWotHandshakes: [
            {
              msgId: 'hs-open',
              senderDid: 'did:key:zExternalUnrated',
              senderName: 'Unrated Person',
              proposedLevel: 2,
              replyRequested: true,
              receivedAt: 1700000000,
            },
          ],
        });
      }
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);

    expect(await screen.findByText('Unrated Person')).toBeInTheDocument();
    // Only the single external unrated contact gets the exclamation indicator & clickable amber badge
    const indicators = screen.getAllByTestId('contact-unrated-indicator');
    expect(indicators).toHaveLength(1);
    const unratedBadges = screen.getAllByTestId('contact-unrated-badge');
    expect(unratedBadges).toHaveLength(1);

    // PendingHandshakesList remains expanded with full radio cards (never collapsed)
    expect(screen.getByTestId('handshake-item-hs-open')).toBeInTheDocument();
    expect(screen.queryByTestId('trust-level-collapsed-summary')).not.toBeInTheDocument();
    expect(screen.getByRole('radiogroup')).toBeInTheDocument();

    // Clicking the avatar exclamation indicator opens ContactDialog for editing
    fireEvent.click(indicators[0]);
    expect(screen.getByTestId('contact-dialog')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByTestId('contact-dialog')).not.toBeInTheDocument();

    // Clicking the unrated badge also opens ContactDialog for editing
    fireEvent.click(unratedBadges[0]);
    expect(screen.getByTestId('contact-dialog')).toBeInTheDocument();
  });

  it('merges incoming contact URI syncUrls into an existing contact without overwriting notes', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') {
        return Promise.resolve([
          {
            did: 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK',
            profile: {
              id: 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK',
              firstName: 'Alice',
              lastName: 'Alt',
            },
            tags: ['verein'],
            notes: 'Keep this note',
            trustLevel: 2,
            addedAt: '2026-01-01',
            syncs: [{ readUrl: 'https://old.example/d', writeUrl: 'https://old.example/s', dropPub: 'PubOld' }],
          },
        ]);
      }
      if (cmd === 'get_post_inbox_summary') {
        return Promise.resolve({ pendingWotHandshakes: [] });
      }
      return Promise.resolve(undefined);
    });

    const payload =
      'humoco://contact?did=did%3Akey%3Az6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK&name=Alice%20Neu&sync=https%3A%2F%2Fold.example%2Fs&sync=https%3A%2F%2Fnew.example%2Fs&v=1';
    render(<AddressBook onBack={mockOnBack} initialContactPayload={payload} />);

    const dialog = await screen.findByTestId('contact-dialog');
    expect(dialog).toHaveAttribute('data-edit-did', 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK');
    expect(dialog).toHaveAttribute('data-edit-notes', 'Keep this note');
    expect(dialog).toHaveAttribute(
      'data-edit-syncs',
      JSON.stringify(['https://old.example/s', 'https://new.example/s/sync.php']),
    );
    expect(dialog).toHaveAttribute('data-merged-sync-count', '1');
  });

  it('passes mergedSyncCount=0 when re-importing only an already-known syncUrl or editing normally', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') {
        return Promise.resolve([
          {
            did: 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK',
            profile: {
              id: 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK',
              firstName: 'Alice',
              lastName: 'Alt',
            },
            tags: ['verein'],
            notes: 'Keep this note',
            trustLevel: 2,
            addedAt: '2026-01-01',
            syncs: [{ readUrl: 'https://old.example/d', writeUrl: 'https://old.example/s', dropPub: 'PubOld' }],
          },
        ]);
      }
      if (cmd === 'get_post_inbox_summary') {
        return Promise.resolve({ pendingWotHandshakes: [] });
      }
      return Promise.resolve(undefined);
    });

    const duplicatePayload =
      'humoco://contact?did=did%3Akey%3Az6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK&name=Alice%20Alt&sync=https%3A%2F%2Fold.example%2Fs&v=1';
    render(<AddressBook onBack={mockOnBack} initialContactPayload={duplicatePayload} />);

    const dialog = await screen.findByTestId('contact-dialog');
    expect(dialog).toHaveAttribute('data-merged-sync-count', '0');
  });

  it('merges syncUrls into existing contact when re-importing humoco://contact via AddContactModal', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') {
        return Promise.resolve([
          {
            did: 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK',
            profile: {
              id: 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK',
              firstName: 'Alice',
              lastName: 'Alt',
            },
            tags: ['verein'],
            notes: 'Preserve this note',
            trustLevel: 2,
            addedAt: '2026-01-01',
            syncs: [{ readUrl: 'https://old.example/d', writeUrl: 'https://old.example/s', dropPub: 'PubOld' }],
          },
        ]);
      }
      if (cmd === 'get_post_inbox_summary') {
        return Promise.resolve({ pendingWotHandshakes: [] });
      }
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="simple">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>,
    );

    const addBtn = await screen.findByRole('button', { name: /contacts\.addContact|Add Contact|Kontakt hinzufügen/i });
    fireEvent.click(addBtn);

    const input = await screen.findByTestId('smart-contact-input');
    fireEvent.change(input, {
      target: {
        value:
          'humoco://contact?did=did%3Akey%3Az6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK&name=Alice%20Neu&sync=https%3A%2F%2Fold.example%2Fs&sync=https%3A%2F%2Fextra.example%2Fs&v=1',
      },
    });
    fireEvent.click(screen.getByTestId('smart-contact-submit'));

    const dialog = await screen.findByTestId('contact-dialog');
    expect(dialog).toHaveAttribute('data-edit-did', 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK');
    expect(dialog).toHaveAttribute('data-edit-notes', 'Preserve this note');
    expect(dialog).toHaveAttribute(
      'data-edit-syncs',
      JSON.stringify(['https://old.example/s', 'https://extra.example/s/sync.php']),
    );
    expect(dialog).toHaveAttribute('data-merged-sync-count', '1');
  });

  it('translates raw backend error codes in AddressBook sync feedback', async () => {
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(mockContacts);
      if (cmd === 'get_post_inbox_summary') return Promise.resolve({ pendingWotHandshakes: [] });
      if (cmd === 'sync_market_channels') {
        return Promise.resolve({
          status: 'completed',
          uploadedTo: 0,
          polledSyncs: 1,
          importedCards: 0,
          importedWotLists: 0,
          errors: ['error.sync.unreachable'],
        });
      }
      if (cmd === 'sync_post_channels') {
        return Promise.resolve({ uploadedTo: 0, polledSyncs: 0, errors: [] });
      }
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);
    fireEvent.click(await screen.findByTestId('page-header-more-actions'));
    fireEvent.click(await screen.findByTestId('sync-services-button'));

    expect(
      await screen.findByText(/Postbox is currently unreachable|Online-Postfach ist derzeit nicht erreichbar/i),
    ).toBeInTheDocument();
    expect(screen.queryByText(/error\.sync\.unreachable/)).not.toBeInTheDocument();
  });

  it('hides message-contact button for contacts without an eligible Post sync while keeping pay button visible', async () => {
    const ineligibleContacts: Contact[] = [
      {
        did: 'did:key:zNoSync',
        profile: { id: 'did:key:zNoSync', firstName: 'No', lastName: 'Sync' },
        tags: [],
        addedAt: '2026-01-01',
        syncs: [],
      },
      {
        did: 'did:key:zRevokedSync',
        profile: { id: 'did:key:zRevokedSync', firstName: 'Revoked', lastName: 'Sync' },
        tags: [],
        addedAt: '2026-01-01',
        syncs: [
          {
            readUrl: 'https://revoked.example/d',
            writeUrl: 'https://revoked.example/sync.php',
            dropPub: 'PubRevoked',
            status: 'revoked',
          },
        ],
      },
      {
        did: 'did:key:zPendingAuthSync',
        profile: { id: 'did:key:zPendingAuthSync', firstName: 'Pending', lastName: 'Auth' },
        tags: [],
        addedAt: '2026-01-01',
        syncs: [
          {
            readUrl: 'https://pending.example/d',
            writeUrl: 'https://pending.example/sync.php',
            dropPub: 'PubPending',
            status: 'pending_auth',
          },
        ],
      },
      {
        did: 'did:key:zReadOnlySync',
        profile: { id: 'did:key:zReadOnlySync', firstName: 'Read', lastName: 'Only' },
        tags: [],
        addedAt: '2026-01-01',
        syncs: [
          {
            readUrl: 'https://readonly.example/d',
            writeUrl: '   ',
            dropPub: 'PubReadOnly',
            status: 'active',
          },
        ],
      },
    ];

    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(ineligibleContacts);
      if (cmd === 'get_post_inbox_summary') return Promise.resolve({ pendingWotHandshakes: [], messageThreads: [] });
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);
    await screen.findByText('No Sync');

    for (const contact of ineligibleContacts) {
      expect(screen.queryByTestId(`message-contact-${contact.did}`)).not.toBeInTheDocument();
      const payBtn = screen.getByTestId(`pay-contact-${contact.did}`);
      expect(payBtn).toBeInTheDocument();
      expect(payBtn.querySelector('.lucide-banknote')).toBeInTheDocument();
      expect(payBtn.querySelector('.lucide-send')).not.toBeInTheDocument();
    }
  });

  it('shows message-contact button for active Post sync and opens ComposeMessageModal when no direct thread exists', async () => {
    const activeContact: Contact = {
      did: 'did:key:zActiveMsg1',
      profile: { id: 'did:key:zActiveMsg1', firstName: 'Alice', lastName: 'Postbox' },
      tags: [],
      addedAt: '2026-01-01',
      syncs: [
        {
          readUrl: 'https://alice.example/d',
          writeUrl: 'https://alice.example/sync.php',
          dropPub: 'PubAlice',
          status: 'active',
        },
      ],
    };

    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve([activeContact]);
      if (cmd === 'get_post_inbox_summary') return Promise.resolve({ pendingWotHandshakes: [], messageThreads: [] });
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);
    const messageBtn = await screen.findByTestId('message-contact-did:key:zActiveMsg1');
    fireEvent.click(messageBtn);

    const form = await screen.findByTestId('compose-message-form');
    expect(form).toBeInTheDocument();
    expect(screen.getByText(/To: Alice Postbox|An: Alice Postbox/)).toBeInTheDocument();
    expect(screen.queryByTestId('compose-no-sync-warning')).not.toBeInTheDocument();
    fireEvent.change(screen.getByTestId('compose-message-input'), { target: { value: 'Hallo Alice' } });
    expect(screen.getByTestId('compose-message-submit')).toBeEnabled();
    expect(mockNavigate).not.toHaveBeenCalled();
  });

  it('navigates directly to an existing direct message thread when clicking message-contact button', async () => {
    const activeContact: Contact = {
      did: 'did:key:zExistingThread1',
      profile: { id: 'did:key:zExistingThread1', firstName: 'Bob', lastName: 'Thread' },
      tags: [],
      addedAt: '2026-01-01',
      syncs: [
        {
          readUrl: 'https://bob.example/d',
          writeUrl: 'https://bob.example/sync.php',
          dropPub: 'PubBob',
          status: 'active',
        },
      ],
    };

    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve([activeContact]);
      if (cmd === 'get_post_inbox_summary') {
        return Promise.resolve({
          pendingWotHandshakes: [],
          messageThreads: [
            {
              threadId: 'thread-direct-1',
              context: { kind: 'direct' },
              counterpartyDid: 'did:key:zExistingThread1',
              isContact: true,
              createdAt: 1700000000,
              updatedAt: 1700000001,
              unread: false,
              replySyncs: [],
              messages: [],
            },
          ],
        });
      }
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);
    const messageBtn = await screen.findByTestId('message-contact-did:key:zExistingThread1');
    fireEvent.click(messageBtn);

    await waitFor(() => {
      expect(mockNavigate).toHaveBeenCalledWith({
        view: 'messages',
        initialThreadId: 'thread-direct-1',
      });
    });
    expect(screen.queryByTestId('compose-message-form')).not.toBeInTheDocument();
  });

  it('ignores stale inbox lookup result when clicking two contacts rapidly out of order', async () => {
    const alice: Contact = {
      did: 'did:key:zRapidAlice',
      profile: { id: 'did:key:zRapidAlice', firstName: 'Alice', lastName: 'First' },
      tags: [],
      addedAt: '2026-01-01',
      syncs: [
        {
          readUrl: 'https://alice.example/d',
          writeUrl: 'https://alice.example/sync.php',
          dropPub: 'PubAlice',
          status: 'active',
        },
      ],
    };
    const bob: Contact = {
      did: 'did:key:zRapidBob',
      profile: { id: 'did:key:zRapidBob', firstName: 'Bob', lastName: 'Second' },
      tags: [],
      addedAt: '2026-01-01',
      syncs: [
        {
          readUrl: 'https://bob.example/d',
          writeUrl: 'https://bob.example/sync.php',
          dropPub: 'PubBob',
          status: 'active',
        },
      ],
    };

    const pendingLookups: Array<(value: { pendingWotHandshakes: never[]; messageThreads: never[] }) => void> = [];
    let deferLookups = false;

    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve([alice, bob]);
      if (cmd === 'get_post_inbox_summary') {
        if (!deferLookups) {
          return Promise.resolve({ pendingWotHandshakes: [], messageThreads: [] });
        }
        return new Promise((resolve) => {
          pendingLookups.push(resolve);
        });
      }
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);
    const aliceBtn = await screen.findByTestId('message-contact-did:key:zRapidAlice');
    const bobBtn = await screen.findByTestId('message-contact-did:key:zRapidBob');

    deferLookups = true;
    fireEvent.click(aliceBtn);
    fireEvent.click(bobBtn);

    await waitFor(() => {
      expect(pendingLookups).toHaveLength(2);
    });

    await act(async () => {
      pendingLookups[1]({ pendingWotHandshakes: [], messageThreads: [] });
    });
    expect(await screen.findByText(/To: Bob Second|An: Bob Second/)).toBeInTheDocument();

    await act(async () => {
      pendingLookups[0]({ pendingWotHandshakes: [], messageThreads: [] });
    });
    expect(screen.getByText(/To: Bob Second|An: Bob Second/)).toBeInTheDocument();
    expect(screen.queryByText(/To: Alice First|An: Alice First/)).not.toBeInTheDocument();
  });

  it('removes the pencil button from contact cards, opens read-only view on card click, and returns to live view after edit cancel/save', async () => {
    let contactsState: Contact[] = [
      {
        did: 'did:key:zViewTarget',
        profile: { id: 'did:key:zViewTarget', firstName: 'Clara', lastName: 'Berg', organization: 'Nachbarschaft' },
        trustLevel: 2,
        tags: ['Friends'],
        notes: 'Initial note',
        addedAt: '2026-01-01',
      },
    ];
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') {
        return Promise.resolve(contactsState);
      }
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);
    const cardBtn = await screen.findByTestId('view-contact-did:key:zViewTarget');

    // No pencil button directly on the card anymore
    expect(screen.queryByTitle(/contacts\.editProfile|Edit/i)).not.toBeInTheDocument();

    // Clicking the card opens the read-only view dialog (not the edit dialog)
    fireEvent.click(cardBtn);
    expect(await screen.findByTestId('contact-view-dialog')).toBeInTheDocument();
    expect(screen.queryByTestId('contact-dialog')).not.toBeInTheDocument();
    expect(screen.getByText('Initial note')).toBeInTheDocument();

    // Clicking the pencil inside the read-only view switches to edit mode
    fireEvent.click(screen.getByTestId('contact-view-edit-button'));
    expect(screen.getByTestId('contact-dialog')).toBeInTheDocument();
    expect(screen.queryByTestId('contact-view-dialog')).not.toBeInTheDocument();

    // Canceling edit returns cleanly to the read-only view
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(await screen.findByTestId('contact-view-dialog')).toBeInTheDocument();
    expect(screen.queryByTestId('contact-dialog')).not.toBeInTheDocument();

    // Updating contacts state in the background refreshes the open view live (no stale snapshot)
    fireEvent.click(screen.getByTestId('contact-view-edit-button'));
    contactsState = [
      {
        ...contactsState[0],
        notes: 'Updated live note',
      },
    ];
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => {
      expect(screen.getByTestId('contact-view-dialog')).toBeInTheDocument();
      expect(screen.getByText('Updated live note')).toBeInTheDocument();
    });
  });

  it('opens matching contact in read-only view for initialViewContactDid even when search filter excludes it, and ignores unknown DIDs', async () => {
    const { rerender } = render(
      <AddressBook
        onBack={mockOnBack}
        initialSearchQuery="nomatch-filter"
        initialViewContactDid="did:key:z456"
      />,
    );

    expect(await screen.findByTestId('contact-view-dialog')).toBeInTheDocument();
    expect(screen.getByText('Jane Smith')).toBeInTheDocument();

    // Unknown DID is a safe no-op
    fireEvent.click(screen.getByRole('button', { name: 'Close' }));
    rerender(
      <AddressBook
        onBack={mockOnBack}
        initialSearchQuery="nomatch-filter"
        initialViewContactDid="did:key:zDoesNotExist"
      />,
    );
    await waitFor(() => {
      expect(screen.queryByTestId('contact-view-dialog')).not.toBeInTheDocument();
    });
  });

  it('does not open the read-only view when clicking card action buttons like delete or pay', async () => {
    render(<AddressBook onBack={mockOnBack} />);
    const payBtn = await screen.findByTestId('pay-contact-did:key:z123');
    fireEvent.click(payBtn);
    expect(mockNavigate).toHaveBeenCalledWith({
      view: 'send_vouchers',
      initialRecipientId: 'did:key:z123',
    });
    expect(screen.queryByTestId('contact-view-dialog')).not.toBeInTheDocument();
  });

  it('closes the read-only view before opening delete confirmation and clears viewingContactDid after deletion', async () => {
    let contactsState: Contact[] = [
      {
        did: 'did:key:zDelTarget',
        profile: { id: 'did:key:zDelTarget', firstName: 'Del', lastName: 'User' },
        trustLevel: 1,
        tags: [],
        addedAt: '2026-01-01',
      },
    ];
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') {
        return Promise.resolve(contactsState);
      }
      if (cmd === 'delete_contact') {
        contactsState = [];
        return Promise.resolve(undefined);
      }
      return Promise.resolve(undefined);
    });

    render(<AddressBook onBack={mockOnBack} />);
    fireEvent.click(await screen.findByTestId('view-contact-did:key:zDelTarget'));
    expect(await screen.findByTestId('contact-view-dialog')).toBeInTheDocument();

    // Clicking delete closes the read-only view immediately so only ConfirmationModal stays open
    fireEvent.click(screen.getByTestId('contact-view-delete-button'));
    expect(screen.queryByTestId('contact-view-dialog')).not.toBeInTheDocument();
    expect(screen.getAllByRole('dialog')).toHaveLength(1);

    // Confirming deletion clears viewingContactDid (no zombie modal if the contact is re-added later)
    fireEvent.click(screen.getByRole('button', { name: /contacts\.deleteConfirmButton|Delete|Löschen/i }));
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith('delete_contact', {
        did: 'did:key:zDelTarget',
        password: undefined,
        preserveManualCard: false,
      });
    });
    expect(screen.queryByTestId('contact-view-dialog')).not.toBeInTheDocument();
  });

  it('shows mutual vs one-sided indicators in simple mode and full explanation in view dialog', async () => {
    const nowSecs = Math.floor(Date.now() / 1000);
    const contactsWithMutualState: Contact[] = [
      {
        did: 'did:key:zMutualPeer',
        profile: { id: 'did:key:zMutualPeer', firstName: 'Maya', lastName: 'Mutual' },
        tags: [],
        addedAt: '2026-01-01',
        trustLevel: 2,
        hasPeerList: true,
        peerListUpdatedAt: nowSecs - 10 * 86_400,
        isMutualContact: true,
        syncs: [],
      },
      {
        did: 'did:key:zOneSidedPeer',
        profile: { id: 'did:key:zOneSidedPeer', firstName: 'Otto', lastName: 'OneSided' },
        tags: [],
        addedAt: '2026-01-01',
        trustLevel: 1,
        hasPeerList: true,
        peerListUpdatedAt: nowSecs - 120 * 86_400,
        isMutualContact: false,
        syncs: [],
      },
      {
        did: 'did:key:zNoListPeer',
        profile: { id: 'did:key:zNoListPeer', firstName: 'Nora', lastName: 'NoList' },
        tags: [],
        addedAt: '2026-01-01',
        trustLevel: 1,
        hasPeerList: false,
        peerListUpdatedAt: null,
        isMutualContact: false,
        syncs: [],
      },
    ];
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(contactsWithMutualState);
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="simple">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText('Maya Mutual')).toBeInTheDocument();
    });

    expect(screen.getAllByTestId('contact-mutual-indicator')).toHaveLength(1);
    expect(screen.getAllByTestId('contact-one-sided-indicator')).toHaveLength(2);
    // Only Otto (> 90 days WITH hasPeerList) shows the inactivity clock icon; Nora (no list) does not.
    expect(screen.getAllByTestId('contact-peer-inactive-indicator')).toHaveLength(1);
    // Simple mode hides "no online postbox" row.
    expect(screen.queryByTestId('contact-no-sync-badge')).not.toBeInTheDocument();

    // Opening Otto's detail dialog exposes plain-language mutual + age text for touch users.
    fireEvent.click(screen.getByTestId('view-contact-did:key:zOneSidedPeer'));
    expect(await screen.findByTestId('contact-view-mutual-status')).toHaveTextContent(
      /Einseitiger Kontakt|One-sided contact/i
    );
    expect(screen.getByTestId('contact-view-peer-list-age')).toHaveTextContent(
      /3 Monaten|3 months/i
    );
  });

  it('shows "Kein Online-Postfach" notice in expert mode when contact has no sync endpoints', async () => {
    const offlineContact: Contact[] = [
      {
        did: 'did:key:zOfflineOnly',
        profile: { id: 'did:key:zOfflineOnly', firstName: 'Lena', lastName: 'Local' },
        tags: [],
        addedAt: '2026-01-01',
        trustLevel: 2,
        syncs: [],
      },
    ];
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(offlineContact);
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="expert">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    await waitFor(() => {
      expect(screen.getByText('Lena Local')).toBeInTheDocument();
    });

    const noSync = screen.getByTestId('contact-no-sync-badge');
    expect(noSync).toBeInTheDocument();
    expect(noSync).toHaveTextContent(/Kein Online-Postfach|No Postbox/i);
    expect(noSync).toHaveAttribute('title', expect.stringMatching(/QR-Code|QR code/i));
    expect(screen.queryByTestId('contact-has-sync-badge')).not.toBeInTheDocument();

    // Clicking the Expert DID copy button must NOT open the contact view dialog.
    fireEvent.click(screen.getByTestId('tech-id-copy'));
    expect(screen.queryByTestId('contact-view-dialog')).not.toBeInTheDocument();

    // Clicking a non-interactive badge (e.g. one-sided indicator) DOES open the detail dialog.
    fireEvent.click(screen.getByTestId('contact-one-sided-indicator'));
    expect(await screen.findByTestId('contact-view-dialog')).toBeInTheDocument();
  });

  it('shows 1-year stale wording in ContactViewDialog when peer list is older than 1 year', async () => {
    const nowSecs = Math.floor(Date.now() / 1000);
    const staleContact: Contact[] = [
      {
        did: 'did:key:zStalePeer',
        profile: { id: 'did:key:zStalePeer', firstName: 'Sven', lastName: 'Stale' },
        tags: [],
        addedAt: '2024-01-01',
        trustLevel: 2,
        hasPeerList: true,
        peerListUpdatedAt: nowSecs - 400 * 86_400,
        isMutualContact: false,
        syncs: [],
      },
    ];
    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve(staleContact);
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="simple">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    fireEvent.click(await screen.findByTestId('view-contact-did:key:zStalePeer'));
    expect(await screen.findByTestId('contact-view-peer-list-age')).toHaveTextContent(
      /über einem Jahr|over a year/i
    );
  });

  it('opens Network Atlas when clicking trust badge on level>=1 contact without opening ContactViewDialog, and keeps level-0 non-clickable', async () => {
    const ratedContacts: Contact[] = [
      {
        did: 'did:key:zLevel2Peer',
        profile: { id: 'did:key:zLevel2Peer', firstName: 'Lena', lastName: 'Level2' },
        tags: [],
        addedAt: '2026-01-01',
        trustLevel: 2,
        syncs: [],
      },
      {
        did: 'did:key:zLevel0Peer',
        profile: { id: 'did:key:zLevel0Peer', firstName: 'Lukas', lastName: 'Level0' },
        tags: [],
        addedAt: '2026-01-01',
        trustLevel: 0,
        syncs: [],
      },
    ];
    (invoke as Mock).mockImplementation((cmd: string, args?: { creatorId?: string; guarantorIds?: string[] }) => {
      if (cmd === 'get_contacts') return Promise.resolve(ratedContacts);
      if (cmd === 'evaluate_voucher_trust_preview' && args?.creatorId === 'did:key:zLevel2Peer') {
        return Promise.resolve({
          score: 0.6,
          trustPercent: 60,
          isOwnVoucher: false,
          blockedByOffender: false,
          shortestHops: 1,
          additionalPathsCount: 0,
          viaGuarantor: false,
          bestPathNames: [],
          targetNodeKey: 'lena-atlas-key01',
        });
      }
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="simple">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    const atlasBtn = await screen.findByTestId('contact-trust-atlas-link');
    expect(screen.getAllByTestId('contact-trust-atlas-link')).toHaveLength(1);
    fireEvent.click(atlasBtn);

    await waitFor(() => {
      expect(mockNavigate).toHaveBeenCalledWith({
        view: 'network_atlas',
        initialTargetKey: 'lena-atlas-key01',
        initialDepth: 2,
      });
    });
    expect(screen.queryByTestId('contact-view-dialog')).toBeNull();
    expect(invoke).toHaveBeenCalledWith('evaluate_voucher_trust_preview', {
      creatorId: 'did:key:zLevel2Peer',
      guarantorIds: [],
    });

    mockNavigate.mockClear();
    fireEvent.click(screen.getByTestId('view-contact-did:key:zLevel2Peer'));
    fireEvent.click(await screen.findByTestId('contact-view-trust-atlas-link'));
    await waitFor(() => {
      expect(mockNavigate).toHaveBeenCalledWith({
        view: 'network_atlas',
        initialTargetKey: 'lena-atlas-key01',
        initialDepth: 2,
      });
    });
  });

  it('asks for confirmation before unlinking a contact from a group (cancel aborts, confirm unlinks)', async () => {
    const bobPhone: Contact = {
      did: 'did:key:zBobPhone1111',
      profile: { id: 'did:key:zBobPhone1111', firstName: 'Bob', lastName: 'Muster' },
      tags: [],
      addedAt: '2026-01-01T00:00:00Z',
      trustLevel: 3,
      groupId: 'g-bob',
      groupName: 'Bob Muster',
      accountLabel: 'Handy',
    };
    const bobVault: Contact = {
      did: 'did:key:zBobVault2222',
      profile: { id: 'did:key:zBobVault2222', firstName: 'Bob', lastName: 'Muster' },
      tags: [],
      addedAt: '2026-01-02T00:00:00Z',
      trustLevel: 2,
      groupId: 'g-bob',
      groupName: 'Bob Muster',
      accountLabel: 'Tresor',
    };

    (invoke as Mock).mockImplementation((cmd: string) => {
      if (cmd === 'get_contacts') return Promise.resolve([bobPhone, bobVault]);
      if (cmd === 'unlink_contact_from_group') return Promise.resolve(undefined);
      if (cmd === 'get_wot_summary') return Promise.resolve(null);
      if (cmd === 'get_wot_providers') return Promise.resolve([]);
      if (cmd === 'get_known_cards') return Promise.resolve([]);
      if (cmd === 'get_pending_wot_handshakes') return Promise.resolve([]);
      if (cmd === 'get_sync_overview_status') return Promise.resolve(null);
      if (cmd === 'get_recovery_protection_status') return Promise.resolve(null);
      if (cmd === 'list_guardian_assignments') return Promise.resolve([]);
      return Promise.resolve(undefined);
    });

    render(
      <UiModeProvider initialMode="simple">
        <AddressBook onBack={mockOnBack} />
      </UiModeProvider>
    );

    const toggleBtn = await screen.findByTestId('contact-group-toggle-g-bob');
    fireEvent.click(toggleBtn);

    const unlinkBtn = await screen.findByTestId(`contact-group-unlink-${bobVault.did}`);
    fireEvent.click(unlinkBtn);

    expect(await screen.findByText('Ungroup account?')).toBeInTheDocument();
    expect(screen.getByText(/the group will be dissolved/i)).toBeInTheDocument();
    expect(invoke).not.toHaveBeenCalledWith(
      'unlink_contact_from_group',
      expect.anything(),
    );

    // Cancel must leave the contact grouped.
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    await waitFor(() => {
      expect(screen.queryByText('Ungroup account?')).not.toBeInTheDocument();
    });
    expect(invoke).not.toHaveBeenCalledWith(
      'unlink_contact_from_group',
      expect.anything(),
    );

    // Canceling unlink initiated from ContactViewDialog reopens ContactViewDialog.
    fireEvent.click(screen.getByText('Tresor'));
    const viewUnlinkBtn = await screen.findByTestId('contact-view-unlink-button');
    fireEvent.click(viewUnlinkBtn);
    expect(await screen.findByText('Ungroup account?')).toBeInTheDocument();
    expect(screen.queryByTestId('contact-view-dialog')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(await screen.findByTestId('contact-view-dialog')).toBeInTheDocument();

    // Confirming unlink from ContactViewDialog invokes unlink_contact_from_group with the exact DID.
    fireEvent.click(screen.getByTestId('contact-view-unlink-button'));
    const dialog = (await screen.findByText('Ungroup account?')).closest('div[role="dialog"]');
    expect(dialog).not.toBeNull();
    const confirmButtons = screen.getAllByRole('button', { name: /^Ungroup$/i });
    fireEvent.click(confirmButtons[confirmButtons.length - 1]);

    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith('unlink_contact_from_group', {
        did: bobVault.did,
        password: undefined,
      });
    });
  });
});
