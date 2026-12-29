import { render, screen, waitFor, fireEvent } from '@testing-library/react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import ContactDialog from '../ContactDialog';
import { UiModeProvider } from '../../../context/UiModeContext';
import { contactService } from '../../../services/contactService';
import { marketService } from '../../../services/marketService';
import { profileService } from '../../../services/profileService';
import { Contact } from '../../../types';

vi.mock('../../../services/contactService', () => ({
  contactService: {
    getContacts: vi.fn().mockResolvedValue([]),
  },
}));

vi.mock('../../../services/marketService', () => ({
  marketService: {
    previewContactTrustChange: vi.fn().mockResolvedValue(null),
    probePublicSync: vi.fn(),
    probeContactSyncs: vi.fn().mockResolvedValue([]),
    resolveCardRecipient: vi.fn(),
  },
}));

vi.mock('../../../services/profileService', () => ({
  profileService: {
    getUserId: vi.fn().mockResolvedValue('did:key:zOwnRootIdentity999999'),
  },
}));

vi.mock('../../../utils/log', () => ({
  logger: {
    info: vi.fn(),
    error: vi.fn(),
    warn: vi.fn(),
  },
}));

describe('ContactDialog Component', () => {
  const mockOnClose = vi.fn();
  const mockOnSave = vi.fn().mockResolvedValue(undefined);

  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    vi.mocked(contactService.getContacts).mockResolvedValue([]);
  });

  it('hides sync endpoints and edit-mode DID input in Simple mode while keeping new-contact DID input visible', () => {
    const existing: Contact = {
      did: 'did:key:z12345',
      profile: {
        id: 'did:key:z12345',
        firstName: 'Alice',
        lastName: 'Tester',
      },
      tags: ['friends'],
      addedAt: '2024-01-01',
      syncs: [
        {
          readUrl: 'https://sync1.example.com/sync.php',
          writeUrl: 'https://sync1.example.com/sync.php',
          dropPub: 'Pub1',
        },
      ],
    };

    const { rerender } = render(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
      />
    );

    expect(screen.getByTestId('contact-did-input')).toBeInTheDocument();
    expect(screen.queryByPlaceholderText(/https:\/\/sync-server\./i)).not.toBeInTheDocument();

    rerender(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
        existingContact={existing}
      />
    );

    expect(screen.queryByTestId('contact-did-input')).not.toBeInTheDocument();
    expect(screen.queryByText('sync1.example.com')).not.toBeInTheDocument();
  });

  it('renders existing contact with drops in Expert mode', () => {
    const existing: Contact = {
      did: 'did:key:z12345',
      profile: {
        id: 'did:key:z12345',
        firstName: 'Alice',
        lastName: 'Tester',
      },
      tags: ['friends'],
      addedAt: '2024-01-01',
      syncs: [
        {
          readUrl: 'https://sync1.example.com/sync.php',
          writeUrl: 'https://sync1.example.com/sync.php',
          dropPub: 'Pub1',
          lastSeenAt: 1700000000,
          failCount: 0,
        },
      ],
    };

    render(
      <UiModeProvider initialMode="expert">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={existing}
        />
      </UiModeProvider>
    );

    expect(screen.getByDisplayValue('Alice')).toBeInTheDocument();
    expect(screen.getByText('sync1.example.com')).toBeInTheDocument();
  });

  it('probes and adds a new sync service', async () => {
    vi.mocked(marketService.probePublicSync).mockResolvedValue({
      writeUrl: 'https://new-sync.example.com/sync.php',
      readUrl: 'https://new-sync.example.com/sync.php',
      dropPub: 'NewDropPub789',
      registerUrl: null,
      accessPubkey: 'AccessKey123',
      authorizedChannels: ['post'],
    });

    render(
      <UiModeProvider initialMode="expert">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
        />
      </UiModeProvider>
    );

    const didInput = screen.getByPlaceholderText(/did:key:z\.\.\.|Enter User ID|Benutzer-ID/i);
    fireEvent.change(didInput, { target: { value: 'did:key:zNewContact' } });

    fireEvent.click(screen.getByTestId('contact-syncs-edit-toggle'));
    const syncInput = screen.getByPlaceholderText(/https:\/\/sync-server\./i);
    fireEvent.change(syncInput, { target: { value: 'https://new-sync.example.com/sync.php' } });

    const probeBtn = screen.getByRole('button', { name: /contacts\.syncProbeAndAdd|Prüfen & Hinzufügen|Probe & Add/i });
    fireEvent.click(probeBtn);

    await waitFor(() => {
      expect(marketService.probePublicSync).toHaveBeenCalledWith('https://new-sync.example.com/sync.php');
      expect(screen.getByText('new-sync.example.com')).toBeInTheDocument();
    });

    // Save unrated contact: 1st click triggers nudge, 2nd click saves
    const saveBtn = screen.getByRole('button', { name: /contacts\.saveContact|Save Contact|Kontakt speichern/i });
    fireEvent.click(saveBtn);
    expect(mockOnSave).not.toHaveBeenCalled();
    expect(screen.getByTestId('unrated-save-nudge-banner')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /contacts\.saveWithoutRating|Save without rating|Ohne Einstufung speichern/i }));

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith(
        expect.objectContaining({
          did: 'did:key:zNewContact',
          syncs: [
            expect.objectContaining({
              writeUrl: 'https://new-sync.example.com/sync.php',
              dropPub: 'NewDropPub789',
            }),
          ],
        })
      );
    });
  });

  it('confirms and deletes a configured sync service', async () => {
    const existing: Contact = {
      did: 'did:key:z12345',
      profile: {
        id: 'did:key:z12345',
        firstName: 'Alice',
      },
      tags: [],
      addedAt: '2024-01-01',
      syncs: [
        {
          readUrl: 'https://sync1.example.com/sync.php',
          writeUrl: 'https://sync1.example.com/sync.php',
          dropPub: 'Pub1',
        },
      ],
    };

    render(
      <UiModeProvider initialMode="expert">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={existing}
        />
      </UiModeProvider>
    );

    expect(screen.getByText('sync1.example.com')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('contact-syncs-edit-toggle'));
    // Click trash button
    const deleteBtn = screen.getByTitle(/contacts\.syncDelete|Remove|Entfernen/i);
    fireEvent.click(deleteBtn);

    // Confirmation appears
    expect(screen.getByText(/contacts\.syncDeleteConfirm|Really remove postbox\?|Wirklich entfernen\?/i)).toBeInTheDocument();

    // Confirm deletion
    const confirmBtn = screen.getByRole('button', { name: /contacts\.syncDeleteConfirmBtn|Yes|Ja/i });
    fireEvent.click(confirmBtn);

    // Drop should be gone
    expect(screen.queryByText('sync1.example.com')).not.toBeInTheDocument();

    // Save should now submit drops as [] (2-click nudge for unrated existing contact)
    const saveBtn = screen.getByRole('button', { name: /contacts\.updateContact|Update Contact|Kontakt aktualisieren/i });
    fireEvent.click(saveBtn);
    expect(mockOnSave).not.toHaveBeenCalled();
    expect(screen.getByTestId('unrated-save-nudge-banner')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /contacts\.saveWithoutRating|Save without rating|Ohne Einstufung speichern/i }));

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith(
        expect.objectContaining({
          did: 'did:key:z12345',
          syncs: [],
        })
      );
    });
  });

  it('rejects adding duplicate sync service', async () => {
    const existing: Contact = {
      did: 'did:key:z12345',
      profile: { id: 'did:key:z12345' },
      tags: [],
      addedAt: '2024-01-01',
      syncs: [
        {
          readUrl: 'https://sync1.example.com/sync.php',
          writeUrl: 'https://sync1.example.com/sync.php',
          dropPub: 'Pub1',
        },
      ],
    };

    render(
      <UiModeProvider initialMode="expert">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={existing}
        />
      </UiModeProvider>
    );

    fireEvent.click(screen.getByTestId('contact-syncs-edit-toggle'));
    const syncInput = screen.getByPlaceholderText(/https:\/\/sync-server\./i);
    fireEvent.change(syncInput, { target: { value: 'https://sync1.example.com/sync.php' } });

    const probeBtn = screen.getByRole('button', { name: /contacts\.syncProbeAndAdd|Prüfen & Hinzufügen|Probe & Add/i });
    fireEvent.click(probeBtn);

    expect(screen.getByText(/contacts\.syncAlreadyAdded|already.*added|bereits vorhanden/i)).toBeInTheDocument();
    expect(marketService.probePublicSync).not.toHaveBeenCalled();
  });

  it('enforces limit of max 3 sync services', () => {
    const existing: Contact = {
      did: 'did:key:z12345',
      profile: { id: 'did:key:z12345' },
      tags: [],
      addedAt: '2024-01-01',
      syncs: [
        {
          readUrl: 'https://sync1.example.com/sync.php',
          writeUrl: 'https://sync1.example.com/sync.php',
          dropPub: 'Pub1',
        },
        {
          readUrl: 'https://sync2.example.com/sync.php',
          writeUrl: 'https://sync2.example.com/sync.php',
          dropPub: 'Pub2',
        },
        {
          readUrl: 'https://sync3.example.com/sync.php',
          writeUrl: 'https://sync3.example.com/sync.php',
          dropPub: 'Pub3',
        },
      ],
    };

    render(
      <UiModeProvider initialMode="expert">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={existing}
        />
      </UiModeProvider>
    );

    expect(screen.getByText('sync1.example.com')).toBeInTheDocument();
    expect(screen.getByText('sync2.example.com')).toBeInTheDocument();
    expect(screen.getByText('sync3.example.com')).toBeInTheDocument();
    expect(screen.getByText(/#3 Reserve|#3 Reserva|#3 Réserve|#3 Riserva/i)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('contact-syncs-edit-toggle'));

    // Input field should not be present; limit message shown
    expect(screen.getByText(/contacts\.syncMaxReached|Maximal 3 Online-Postfächer erlaubt|Maximum 3 postboxes allowed/i)).toBeInTheDocument();
    expect(screen.queryByPlaceholderText(/https:\/\/sync-server\./i)).not.toBeInTheDocument();
  });

  it('blocks saving exact own active profile', async () => {
    vi.mocked(profileService.getUserId).mockResolvedValue('did:key:zOwnRootIdentity999999');

    render(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
      />
    );

    const didInput = screen.getByTestId('contact-did-input');
    const saveBtn = screen.getByRole('button', { name: /contacts\.saveContact|Kontakt speichern|Save Contact/i });

    // Exact own active profile -> warning shown, save disabled
    fireEvent.change(didInput, { target: { value: 'did:key:zOwnRootIdentity999999' } });
    await waitFor(() => {
      expect(screen.getByTestId('self-active-profile-warning')).toBeInTheDocument();
    });
    expect(saveBtn).toBeDisabled();
    expect(marketService.previewContactTrustChange).not.toHaveBeenCalled();
  });

  it('normalizes quoted and mixed-case bare DIDs without whitespace in ContactDialog input', () => {
    render(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
      />
    );

    const didInput = screen.getByTestId('contact-did-input');
    fireEvent.change(didInput, {
      target: { value: '„DID:KEY:z6MkuT52y5aBqB9R5e6v18c8P4h5M8Z7v“' },
    });
    expect(didInput).toHaveValue('did:key:z6MkuT52y5aBqB9R5e6v18c8P4h5M8Z7v');
  });

  it('H12: disables Save while resolving card URI and discards stale resolve result after newer edit', async () => {
    let resolveCard!: (val: { recipientId: string; did: string; displayName?: string }) => void;
    vi.mocked(marketService.resolveCardRecipient).mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveCard = resolve;
        }),
    );

    render(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
      />
    );

    const didInput = screen.getByTestId('contact-did-input') as HTMLInputElement;
    const firstNameInput = screen.getByTestId('contact-firstname-input') as HTMLInputElement;
    const saveBtn = screen.getByRole('button', { name: /contacts\.saveContact|Kontakt speichern|Save Contact/i });

    fireEvent.change(didInput, {
      target: { value: 'humoco://card?c=hdr.payload.sig' },
    });

    await waitFor(() => {
      expect(marketService.resolveCardRecipient).toHaveBeenCalledTimes(1);
    });
    expect(saveBtn).toBeDisabled();

    // User overwrites with a fresh valid DID before the async card lookup finishes
    fireEvent.change(didInput, {
      target: { value: 'did:key:z6MkNewerDirectDid111' },
    });
    expect(saveBtn).not.toBeDisabled();

    // Stale resolution finishes afterwards -> must be completely ignored
    resolveCard({
      recipientId: 'did:key:z6MkStaleCardDid999',
      did: 'did:key:z6MkStaleCardDid999',
      displayName: 'Stale Name',
    });

    await waitFor(() => {
      expect(didInput.value).toBe('did:key:z6MkNewerDirectDid111');
      expect(firstNameInput.value).toBe('');
    });
  });

  it('returns null when isOpen is false', () => {
    const { container } = render(
      <ContactDialog
        isOpen={false}
        onClose={mockOnClose}
        onSave={mockOnSave}
      />
    );
    expect(container.firstChild).toBeNull();
  });

  it('surfaces error when probing sync endpoint fails and keeps list intact on cancel delete', async () => {
    vi.mocked(marketService.probePublicSync).mockRejectedValueOnce(new Error('network timeout'));
    const existing: Contact = {
      did: 'did:key:z12345',
      profile: { id: 'did:key:z12345', firstName: 'Alice' },
      tags: [],
      addedAt: '2024-01-01',
      syncs: [
        {
          readUrl: 'https://sync1.example.com/sync.php',
          writeUrl: 'https://sync1.example.com/sync.php',
          dropPub: 'Pub1',
        },
      ],
    };

    render(
      <UiModeProvider initialMode="expert">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={existing}
        />
      </UiModeProvider>
    );

    fireEvent.click(screen.getByTestId('contact-syncs-edit-toggle'));
    const syncInput = screen.getByPlaceholderText(/https:\/\/sync-server\./i);
    fireEvent.change(syncInput, { target: { value: 'https://broken.example.com/sync.php' } });
    const probeBtn = screen.getByRole('button', { name: /contacts\.syncProbeAndAdd|Prüfen & Hinzufügen|Probe & Add/i });
    fireEvent.click(probeBtn);

    await waitFor(() => {
      expect(screen.getByText(/Could not reach postbox|Online-Postfach konnte nicht erreicht werden/i)).toBeInTheDocument();
    });
    expect(screen.queryByText('broken.example.com')).not.toBeInTheDocument();

    const deleteBtn = screen.getByTitle(/contacts\.syncDelete|Remove|Entfernen/i);
    fireEvent.click(deleteBtn);
    const cancelBtn = screen.getByRole('button', { name: /contacts\.syncDeleteCancelBtn|^No$|^Nein$/i });
    fireEvent.click(cancelBtn);
    expect(screen.getByText('sync1.example.com')).toBeInTheDocument();
  });

  it('keeps dialog open and shows error when onSave rejects', async () => {
    mockOnSave.mockRejectedValueOnce(new Error('save boom'));

    render(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
      />
    );

    fireEvent.change(screen.getByTestId('contact-did-input'), {
      target: { value: 'did:key:z6MkSaveFail111' },
    });
    const saveBtn = screen.getByRole('button', { name: /contacts\.saveContact|Kontakt speichern|Save Contact/i });
    fireEvent.click(saveBtn);
    expect(mockOnSave).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: /contacts\.saveWithoutRating|Save without rating|Ohne Einstufung speichern/i }));

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledTimes(1);
      expect(screen.getByText(/save boom/)).toBeInTheDocument();
    });
    expect(mockOnClose).not.toHaveBeenCalled();
  });

  it('hides prefilled DID input and redundant unrated callout in Simple mode', () => {
    const { container } = render(
      <UiModeProvider initialMode="simple">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          initialDid="did:key:z6MkPrefilled123456"
          initialProfile={{ firstName: 'Clara' }}
        />
      </UiModeProvider>
    );

    expect(screen.queryByTestId('contact-did-input')).not.toBeInTheDocument();
    expect(container.textContent).not.toContain('did:key:');
    expect(screen.queryByTestId('unrated-trust-callout')).not.toBeInTheDocument();
    expect(screen.queryByTestId('unrated-trust-sync-hint')).not.toBeInTheDocument();
  });

  it('starts collapsed for already-rated contact, expands on click, stays open when switching levels, and resets on reopen', () => {
    const ratedAlice: Contact = {
      did: 'did:key:z6MkRatedAlice',
      profile: { id: 'did:key:z6MkRatedAlice', firstName: 'Alice' },
      tags: [],
      addedAt: '2026-01-01',
      trustLevel: 2,
    };
    const ratedBob: Contact = {
      did: 'did:key:z6MkRatedBob',
      profile: { id: 'did:key:z6MkRatedBob', firstName: 'Bob' },
      tags: [],
      addedAt: '2026-01-01',
      trustLevel: 1,
    };

    const { rerender } = render(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
        existingContact={ratedAlice}
      />
    );

    // Starts collapsed showing only selected trust level summary
    const summaryBtn = screen.getByTestId('trust-level-collapsed-summary');
    expect(summaryBtn).toBeInTheDocument();
    expect(summaryBtn).toHaveTextContent(/contacts\.trustLevel2|Verlässlicher Kontakt|Reliable contact/i);
    expect(screen.queryByTestId('trust-level-0')).not.toBeInTheDocument();
    expect(screen.queryByTestId('trust-level-collapse-btn')).not.toBeInTheDocument();

    // Expand to see all options
    fireEvent.click(summaryBtn);
    expect(screen.queryByTestId('trust-level-collapsed-summary')).not.toBeInTheDocument();
    expect(screen.getByTestId('trust-level-0')).toBeInTheDocument();
    expect(screen.getByTestId('trust-level-3')).toBeInTheDocument();
    const collapseBtn = screen.getByTestId('trust-level-collapse-btn');
    expect(collapseBtn).toHaveAttribute('aria-expanded', 'true');

    // Selecting a different level keeps options expanded for comparison
    fireEvent.click(screen.getByTestId('trust-level-3'));
    expect(screen.getByTestId('trust-level-0')).toBeInTheDocument();
    expect(screen.getByTestId('trust-hint-levels-1-to-3')).toBeInTheDocument();

    // Manual collapse collapses to the newly selected level
    fireEvent.click(screen.getByTestId('trust-level-collapse-btn'));
    expect(screen.getByTestId('trust-level-collapsed-summary')).toHaveTextContent(/contacts\.trustLevel3|Volles Vertrauen|Full trust/i);

    // Expand again, then switch to another rated contact -> resets to collapsed
    fireEvent.click(screen.getByTestId('trust-level-collapsed-summary'));
    expect(screen.getByTestId('trust-level-0')).toBeInTheDocument();

    rerender(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
        existingContact={ratedBob}
      />
    );
    expect(screen.getByTestId('trust-level-collapsed-summary')).toHaveTextContent(/contacts\.trustLevel1|Grundvertrauen|Basic trust/i);
    expect(screen.queryByTestId('trust-level-0')).not.toBeInTheDocument();
  });

  it('shows contact-message-btn disabled without syncs and invokes onMessageContact when sync is present', async () => {
    const onMessageContact = vi.fn();
    const withoutSync: Contact = {
      did: 'did:key:z6MkContactNoSync',
      profile: { id: 'did:key:z6MkContactNoSync', firstName: 'NoSync' },
      tags: [],
      addedAt: '2026-01-01',
      syncs: [],
    };
    const withSync: Contact = {
      ...withoutSync,
      did: 'did:key:z6MkContactWithSync',
      syncs: [{ readUrl: 'https://sync.example/r', writeUrl: 'https://sync.example/w', dropPub: 'pub1' }],
    };

    const { rerender } = render(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
        existingContact={withoutSync}
        onMessageContact={onMessageContact}
      />
    );

    const disabledBtn = await screen.findByTestId('contact-message-btn');
    expect(disabledBtn).toBeDisabled();
    fireEvent.click(disabledBtn);
    expect(onMessageContact).not.toHaveBeenCalled();

    rerender(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
        existingContact={withSync}
        onMessageContact={onMessageContact}
      />
    );

    const enabledBtn = await screen.findByTestId('contact-message-btn');
    expect(enabledBtn).toBeEnabled();
    fireEvent.click(enabledBtn);
    expect(onMessageContact).toHaveBeenCalledWith(withSync);
  });

  it('keeps contact-message-btn disabled for pending_auth and readUrl-only syncs to match contact cards', async () => {
    const onMessageContact = vi.fn();
    const pendingAuthContact: Contact = {
      did: 'did:key:z6MkContactPendingAuth',
      profile: { id: 'did:key:z6MkContactPendingAuth', firstName: 'Pending' },
      tags: [],
      addedAt: '2026-01-01',
      syncs: [
        {
          readUrl: 'https://pending.example/r',
          writeUrl: 'https://pending.example/w',
          dropPub: 'pubPending',
          status: 'pending_auth',
        },
      ],
    };
    const readOnlyContact: Contact = {
      ...pendingAuthContact,
      did: 'did:key:z6MkContactReadOnly',
      profile: { id: 'did:key:z6MkContactReadOnly', firstName: 'ReadOnly' },
      syncs: [
        {
          readUrl: 'https://readonly.example/r',
          writeUrl: '   ',
          dropPub: 'pubReadOnly',
          status: 'active',
        },
      ],
    };

    const { rerender } = render(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
        existingContact={pendingAuthContact}
        onMessageContact={onMessageContact}
      />
    );

    const pendingBtn = await screen.findByTestId('contact-message-btn');
    expect(pendingBtn).toBeDisabled();
    fireEvent.click(pendingBtn);
    expect(onMessageContact).not.toHaveBeenCalled();

    rerender(
      <ContactDialog
        isOpen={true}
        onClose={mockOnClose}
        onSave={mockOnSave}
        existingContact={readOnlyContact}
        onMessageContact={onMessageContact}
      />
    );

    const readOnlyBtn = await screen.findByTestId('contact-message-btn');
    expect(readOnlyBtn).toBeDisabled();
    fireEvent.click(readOnlyBtn);
    expect(onMessageContact).not.toHaveBeenCalled();
  });

  it('populates pictureUrl from resolved card payload on preview/save and clears it when DID is changed manually', async () => {
    const picUrl = 'data:image/webp;base64,QUJDREVGRw==';
    vi.mocked(marketService.resolveCardRecipient).mockResolvedValue({
      recipientId: 'did:key:z6MkCardWithAvatar111',
      did: 'did:key:z6MkCardWithAvatar111',
      displayName: 'Clara Card',
      pictureUrl: picUrl,
    });

    render(
      <UiModeProvider>
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
        />
      </UiModeProvider>
    );

    const didInput = screen.getByTestId('contact-did-input');
    fireEvent.change(didInput, {
      target: { value: 'humoco://card?c=hdr.payload.sig' },
    });

    await waitFor(() => {
      const img = document.querySelector('img');
      expect(img).not.toBeNull();
      expect(img).toHaveAttribute('src', picUrl);
    });

    const saveBtn = screen.getByRole('button', {
      name: /contacts\.saveContact|Kontakt speichern|Save Contact/i,
    });
    fireEvent.click(saveBtn);
    expect(mockOnSave).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: /contacts\.saveWithoutRating|Save without rating|Ohne Einstufung speichern/i }));

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith(
        expect.objectContaining({
          did: 'did:key:z6MkCardWithAvatar111',
          profile: expect.objectContaining({
            pictureUrl: picUrl,
          }),
        })
      );
    });

    // Manually changing the DID clears the previous card pictureUrl
    fireEvent.change(didInput, {
      target: { value: 'did:key:z6MkManualOtherDid222' },
    });
    await waitFor(() => {
      expect(document.querySelector('img')).toBeNull();
    });
  });

  it('nudges once before saving an unrated contact, clears on selecting a level, and resets when switching contacts', async () => {
    const scrollIntoViewMock = vi.fn();
    const originalScrollIntoView = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = scrollIntoViewMock;
    try {
      const unratedA: Contact = {
        did: 'did:key:z6MkUnratedA',
        profile: { id: 'did:key:z6MkUnratedA', firstName: 'UnratedA' },
        tags: [],
        addedAt: '2026-01-01',
        trustLevel: null,
      };
      const unratedB: Contact = {
        did: 'did:key:z6MkUnratedB',
        profile: { id: 'did:key:z6MkUnratedB', firstName: 'UnratedB' },
        tags: [],
        addedAt: '2026-01-01',
        trustLevel: null,
      };

      const { rerender } = render(
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={unratedA}
        />
      );

      // 1st click triggers nudge and scrolls to trust section
      fireEvent.click(screen.getByRole('button', { name: /contacts\.updateContact|Update Contact|Kontakt aktualisieren/i }));
      expect(mockOnSave).not.toHaveBeenCalled();
      expect(screen.getByTestId('unrated-save-nudge-banner')).toBeInTheDocument();
      expect(screen.getByRole('button', { name: /contacts\.saveWithoutRating|Save without rating|Ohne Einstufung speichern/i })).toBeInTheDocument();
      expect(scrollIntoViewMock).toHaveBeenCalledTimes(1);

      // Switching to another unrated contact resets the nudge state
      rerender(
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={unratedB}
        />
      );
      expect(screen.queryByTestId('unrated-save-nudge-banner')).not.toBeInTheDocument();

      // Trigger nudge again, then select a trust level -> clears banner and restores button immediately
      fireEvent.click(screen.getByRole('button', { name: /contacts\.updateContact|Update Contact|Kontakt aktualisieren/i }));
      expect(screen.getByTestId('unrated-save-nudge-banner')).toBeInTheDocument();
      fireEvent.click(screen.getByTestId('trust-level-2'));
      expect(screen.queryByTestId('unrated-save-nudge-banner')).not.toBeInTheDocument();

      // Now clicking save saves in 1 click with trustLevel: 2
      fireEvent.click(screen.getByRole('button', { name: /contacts\.updateContact|Update Contact|Kontakt aktualisieren/i }));
      await waitFor(() => {
        expect(mockOnSave).toHaveBeenCalledWith(expect.objectContaining({
          did: 'did:key:z6MkUnratedB',
          trustLevel: 2,
        }));
      });
    } finally {
      Element.prototype.scrollIntoView = originalScrollIntoView;
    }
  });

  it('shows postbox warning only for new contacts with a recognized non-self DID and no postbox, while still allowing save', async () => {
    const validDid = 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK';

    // Empty form: no warning
    const { rerender } = render(
      <UiModeProvider initialMode="simple">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
        />
      </UiModeProvider>
    );
    expect(screen.queryByTestId('contact-no-sync-banner')).not.toBeInTheDocument();

    // Partial invalid DID input: no layout-jumping warning
    const didInput = screen.getByTestId('contact-did-input');
    fireEvent.change(didInput, { target: { value: 'd' } });
    expect(screen.queryByTestId('contact-no-sync-banner')).not.toBeInTheDocument();

    // Non-contact URI (e.g. humoco://sync?...): must not trigger missing-postbox warning
    fireEvent.change(didInput, {
      target: { value: 'humoco://sync?url=https%3A%2F%2Fsync.example.org' },
    });
    expect(screen.queryByTestId('contact-no-sync-banner')).not.toBeInTheDocument();

    // Recognized DID without sync URL: warning visible in Simple Mode with role="status"
    fireEvent.change(didInput, { target: { value: validDid } });
    const banner = await screen.findByTestId('contact-no-sync-banner');
    expect(banner).toHaveAttribute('role', 'status');

    // Saving offline without a postbox remains possible
    fireEvent.click(screen.getByTestId('trust-level-2'));
    fireEvent.click(screen.getByRole('button', { name: /contacts\.saveContact|Kontakt speichern|Save Contact/i }));
    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledWith(
        expect.objectContaining({
          did: validDid,
          syncs: [],
          trustLevel: 2,
        })
      );
    });

    // New contact with initialSyncUrls: no warning
    rerender(
      <UiModeProvider initialMode="simple">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          initialDid={validDid}
          initialSyncUrls={['https://sync.example.org/sync.php']}
        />
      </UiModeProvider>
    );
    expect(screen.queryByTestId('contact-no-sync-banner')).not.toBeInTheDocument();

    // Existing contact without syncs: no new-contact warning
    rerender(
      <UiModeProvider initialMode="simple">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={{
            did: validDid,
            profile: { id: validDid, firstName: 'Alice' },
            tags: [],
            addedAt: '2026-01-01',
            trustLevel: 2,
            syncs: [],
          }}
        />
      </UiModeProvider>
    );
    await waitFor(() => {
      expect(screen.queryByTestId('contact-no-sync-banner')).not.toBeInTheDocument();
    });
  });

  it('shows merged postbox banner only for existing contacts with newly merged syncs and hides it when deleted or count is 0', async () => {
    const validDid = 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK';
    const existingWithSync: Contact = {
      did: validDid,
      profile: { id: validDid, firstName: 'Alice' },
      tags: [],
      addedAt: '2026-01-01',
      trustLevel: 2,
      syncs: [
        {
          writeUrl: 'https://new.example.org/sync.php',
          readUrl: '',
          dropPub: '',
          failCount: 0,
          status: 'unverified',
        },
      ],
    };

    const { rerender } = render(
      <UiModeProvider initialMode="simple">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={existingWithSync}
          mergedSyncCount={1}
        />
      </UiModeProvider>
    );

    const mergedBanner = await screen.findByTestId('contact-merged-sync-banner');
    expect(mergedBanner).toHaveAttribute('role', 'status');

    // Normal edit (mergedSyncCount = 0): banner hidden
    rerender(
      <UiModeProvider initialMode="simple">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={existingWithSync}
          mergedSyncCount={0}
        />
      </UiModeProvider>
    );
    expect(screen.queryByTestId('contact-merged-sync-banner')).not.toBeInTheDocument();

    // Existing contact with mergedSyncCount > 0 but all syncs removed: banner hidden
    rerender(
      <UiModeProvider initialMode="simple">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={{ ...existingWithSync, syncs: [] }}
          mergedSyncCount={1}
        />
      </UiModeProvider>
    );
    expect(screen.queryByTestId('contact-merged-sync-banner')).not.toBeInTheDocument();
  });

  it('backfills valid slotId on matching endpoint even when contact already has 3 sync endpoints', async () => {
    const validDid = 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK';
    const rawBytes = new Uint8Array(32).fill(0xcd);
    const slotB64 = globalThis
      .btoa(String.fromCharCode(...rawBytes))
      .replace(/\+/g, '-')
      .replace(/\//g, '_')
      .replace(/=+$/, '');
    const expectedHex = 'cd'.repeat(32);

    const existingWithThreeSyncs: Contact = {
      did: validDid,
      profile: { id: validDid, firstName: 'Bob' },
      tags: [],
      addedAt: '2026-01-01',
      trustLevel: 2,
      syncs: [
        {
          writeUrl: 'https://one.example.org/sync.php',
          readUrl: '',
          dropPub: '',
          failCount: 0,
          status: 'pending_auth',
          slotId: '00'.repeat(32),
        },
        {
          writeUrl: 'https://two.example.org/sync.php',
          readUrl: '',
          dropPub: '',
          failCount: 0,
          status: 'unverified',
        },
        {
          writeUrl: 'https://three.example.org/sync.php',
          readUrl: '',
          dropPub: '',
          failCount: 0,
          status: 'unverified',
        },
      ],
    };

    render(
      <UiModeProvider initialMode="expert">
        <ContactDialog
          isOpen={true}
          onClose={mockOnClose}
          onSave={mockOnSave}
          existingContact={existingWithThreeSyncs}
        />
      </UiModeProvider>
    );

    const didInput = screen.getByTestId('contact-did-input');
    const uri = `humoco://contact?did=${encodeURIComponent(validDid)}&sync=one.example.org&ps=${slotB64}`;
    fireEvent.change(didInput, { target: { value: uri } });

    fireEvent.click(
      screen.getByRole('button', { name: /contacts\.updateContact|Update Contact|Kontakt aktualisieren/i })
    );

    await waitFor(() => {
      expect(mockOnSave).toHaveBeenCalledTimes(1);
    });
    const saved = mockOnSave.mock.calls[0][0] as Contact;
    expect(saved.syncs).toHaveLength(3);
    expect(saved.syncs?.[0].slotId).toBe(expectedHex);
    expect(saved.syncs?.[1].writeUrl).toBe('https://two.example.org/sync.php');
    expect(saved.syncs?.[2].writeUrl).toBe('https://three.example.org/sync.php');
  });

  describe('tag suggestions and live filtering', () => {
    const aliceWithCustomTag: Contact = {
      did: 'did:key:z6MkAliceTags000000000000000000000000000000000',
      profile: {
        id: 'did:key:z6MkAliceTags000000000000000000000000000000000',
        firstName: 'Alice',
      },
      tags: ['Nachbarschaft', 'Verein'],
      addedAt: '2026-01-01',
    };

    const bobUnrated: Contact = {
      did: 'did:key:z6MkBobTags00000000000000000000000000000000000',
      profile: {
        id: 'did:key:z6MkBobTags00000000000000000000000000000000000',
        firstName: 'Bob',
      },
      tags: [],
      trustLevel: 1,
      addedAt: '2026-01-02',
    };

    const openTagsSection = () => {
      fireEvent.click(screen.getByTestId('contact-tags-notes-toggle'));
    };

    it('suggests tags already used on other contacts and allows selecting them for another contact', async () => {
      vi.mocked(contactService.getContacts).mockResolvedValue([aliceWithCustomTag, bobUnrated]);

      render(
        <UiModeProvider initialMode="simple">
          <ContactDialog
            isOpen={true}
            onClose={mockOnClose}
            onSave={mockOnSave}
            existingContact={bobUnrated}
          />
        </UiModeProvider>,
      );

      openTagsSection();

      const suggestionChip = await screen.findByRole('button', { name: 'Nachbarschaft' });
      expect(suggestionChip).toHaveAttribute('aria-pressed', 'false');
      expect(screen.getByRole('button', { name: 'Verein' })).toBeInTheDocument();

      fireEvent.click(suggestionChip);
      expect(suggestionChip).toHaveAttribute('aria-pressed', 'true');

      fireEvent.click(
        screen.getByRole('button', { name: /contacts\.updateContact|Update Contact|Kontakt aktualisieren/i }),
      );

      await waitFor(() => {
        expect(mockOnSave).toHaveBeenCalledTimes(1);
      });
      expect((mockOnSave.mock.calls[0][0] as Contact).tags).toEqual(['Nachbarschaft']);
    });

    it('filters suggested tag chips live as the user types in the tag input', async () => {
      vi.mocked(contactService.getContacts).mockResolvedValue([aliceWithCustomTag, bobUnrated]);

      render(
        <UiModeProvider initialMode="simple">
          <ContactDialog
            isOpen={true}
            onClose={mockOnClose}
            onSave={mockOnSave}
            existingContact={bobUnrated}
          />
        </UiModeProvider>,
      );

      openTagsSection();
      await screen.findByRole('button', { name: 'Nachbarschaft' });
      expect(screen.getByRole('button', { name: 'Verein' })).toBeInTheDocument();

      const input = screen.getByPlaceholderText(/contacts\.addCustomTagPlaceholder|Eigenes Schlagwort|Add custom tag/i);
      fireEvent.change(input, { target: { value: 'nachb' } });

      expect(screen.getByRole('button', { name: 'Nachbarschaft' })).toBeInTheDocument();
      expect(screen.queryByRole('button', { name: 'Verein' })).not.toBeInTheDocument();
      expect(screen.queryByRole('button', { name: /Freunde|Friends|contacts\.tagFriends/i })).not.toBeInTheDocument();

      fireEvent.click(screen.getByRole('button', { name: 'Nachbarschaft' }));
      expect(input).toHaveValue('');
      expect(screen.getByRole('button', { name: 'Nachbarschaft' })).toHaveAttribute('aria-pressed', 'true');
      expect(screen.getByRole('button', { name: 'Verein' })).toBeInTheDocument();
    });

    it('reuses existing casing when adding a tag via Enter instead of creating a duplicate chip', async () => {
      vi.mocked(contactService.getContacts).mockResolvedValue([aliceWithCustomTag, bobUnrated]);

      render(
        <UiModeProvider initialMode="simple">
          <ContactDialog
            isOpen={true}
            onClose={mockOnClose}
            onSave={mockOnSave}
            existingContact={bobUnrated}
          />
        </UiModeProvider>,
      );

      openTagsSection();
      await screen.findByRole('button', { name: 'Nachbarschaft' });

      const input = screen.getByPlaceholderText(/contacts\.addCustomTagPlaceholder|Eigenes Schlagwort|Add custom tag/i);
      fireEvent.change(input, { target: { value: 'nachbarschaft' } });
      fireEvent.keyDown(input, { key: 'Enter' });

      expect(input).toHaveValue('');
      const chips = screen.getAllByRole('button', { name: /^nachbarschaft$/i });
      expect(chips).toHaveLength(1);
      expect(chips[0]).toHaveTextContent('Nachbarschaft');
      expect(chips[0]).toHaveAttribute('aria-pressed', 'true');

      fireEvent.click(
        screen.getByRole('button', { name: /contacts\.updateContact|Update Contact|Kontakt aktualisieren/i }),
      );

      await waitFor(() => {
        expect(mockOnSave).toHaveBeenCalledTimes(1);
      });
      expect((mockOnSave.mock.calls[0][0] as Contact).tags).toEqual(['Nachbarschaft']);
    });

    it('falls back to predefined tags when loading existing contacts fails', async () => {
      vi.mocked(contactService.getContacts).mockRejectedValueOnce(new Error('cache unavailable'));

      render(
        <UiModeProvider initialMode="simple">
          <ContactDialog
            isOpen={true}
            onClose={mockOnClose}
            onSave={mockOnSave}
            existingContact={bobUnrated}
          />
        </UiModeProvider>,
      );

      openTagsSection();

      await waitFor(() => {
        expect(contactService.getContacts).toHaveBeenCalledTimes(1);
      });
      expect(screen.getByRole('button', { name: /Freunde|Friends|contacts\.tagFriends/i })).toBeInTheDocument();
      expect(screen.getByRole('button', { name: /Geschäftlich|Business|contacts\.tagBusiness/i })).toBeInTheDocument();
      expect(screen.getByRole('button', { name: /Favoriten|Favorites|contacts\.tagFavorites/i })).toBeInTheDocument();
    });

    it('marks legacy lowercase predefined tag as active and removes it cleanly on toggle', async () => {
      const legacyContact: Contact = {
        ...bobUnrated,
        tags: ['friends'],
      };

      render(
        <UiModeProvider initialMode="simple">
          <ContactDialog
            isOpen={true}
            onClose={mockOnClose}
            onSave={mockOnSave}
            existingContact={legacyContact}
          />
        </UiModeProvider>,
      );

      const friendsChip = screen.getByRole('button', { name: /Freunde|Friends|contacts\.tagFriends/i });
      expect(friendsChip).toHaveAttribute('aria-pressed', 'true');

      fireEvent.click(friendsChip);
      expect(friendsChip).toHaveAttribute('aria-pressed', 'false');

      fireEvent.click(
        screen.getByRole('button', { name: /contacts\.updateContact|Update Contact|Kontakt aktualisieren/i }),
      );

      await waitFor(() => {
        expect(mockOnSave).toHaveBeenCalledTimes(1);
      });
      expect((mockOnSave.mock.calls[0][0] as Contact).tags).toEqual([]);
    });

    it('ignores Enter while IME composition is active', async () => {
      render(
        <UiModeProvider initialMode="simple">
          <ContactDialog
            isOpen={true}
            onClose={mockOnClose}
            onSave={mockOnSave}
            existingContact={bobUnrated}
          />
        </UiModeProvider>,
      );

      openTagsSection();
      const input = await screen.findByPlaceholderText(
        /contacts\.addCustomTagPlaceholder|Eigenes Schlagwort|Add custom tag/i,
      );
      fireEvent.change(input, { target: { value: 'Tausch' } });
      fireEvent.keyDown(input, { key: 'Enter', isComposing: true });

      expect(input).toHaveValue('Tausch');
      expect(screen.queryByRole('button', { name: 'Tausch' })).not.toBeInTheDocument();
    });
  });
});
