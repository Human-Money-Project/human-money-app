import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { UiModeProvider } from '../../../context/UiModeContext';
import { normalizeShareLink } from '../../../utils/humocoUri';
import { ContactViewDialog } from '../ContactViewDialog';
import { copyToClipboard } from '../../../utils/clipboard';
import type { Contact } from '../../../types';

vi.mock('../../../utils/clipboard', () => ({
  copyToClipboard: vi.fn(),
}));

const baseContact: Contact = {
  did: 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK',
  profile: {
    id: 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK',
    firstName: 'Clara',
    lastName: 'Berg',
    organization: 'Dorfladen',
  },
  trustLevel: 2,
  tags: [],
  notes: '',
  syncs: [
    {
      writeUrl: 'https://postbox.example.org/drop',
      readUrl: 'https://postbox.example.org/drop',
      dropPub: 'abc',
      status: 'active',
      failCount: 0,
    },
  ],
  addedAt: '2026-01-01',
};

describe('ContactViewDialog', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(copyToClipboard).mockResolvedValue(true);
  });

  it('hides DID and sync pills in simple mode and hides empty tags/notes', () => {
    const onEdit = vi.fn();
    render(
      <UiModeProvider initialMode="simple">
        <ContactViewDialog
          contact={baseContact}
          onClose={vi.fn()}
          onEdit={onEdit}
          onDelete={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(screen.getByText('Clara Berg')).toBeInTheDocument();
    expect(screen.getByText('Dorfladen')).toBeInTheDocument();
    expect(screen.queryByTestId('tech-id')).not.toBeInTheDocument();
    expect(screen.queryByText(/postbox\.example\.org/)).not.toBeInTheDocument();
    expect(screen.queryByText('contacts.notes')).not.toBeInTheDocument();
    expect(screen.getByTestId('contact-view-share-button')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('contact-view-edit-button'));
    expect(onEdit).toHaveBeenCalledWith(baseContact);
  });

  it('shows compact middle-truncated TechId, sync host, tags, and notes in expert mode', () => {
    render(
      <UiModeProvider initialMode="expert">
        <ContactViewDialog
          contact={{
            ...baseContact,
            tags: ['Friends'],
            notes: 'Trifft sich freitags.',
          }}
          onClose={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(screen.getByTestId('tech-id')).toBeInTheDocument();
    expect(screen.getByTestId('tech-id-value')).toHaveTextContent('did:key:z6MkhaXg…2doK');
    expect(screen.getByText('postbox.example.org')).toBeInTheDocument();
    expect(screen.getByText('Trifft sich freitags.')).toBeInTheDocument();
    expect(screen.getByText(/Friends|Freunde/)).toBeInTheDocument();
  });

  it('shares only public contact fields outside Advanced, swaps revoked sync for replacement, and omits ps/pt/notes/trust', async () => {
    const contactWithSecretsAndRevoked: Contact = {
      ...baseContact,
      notes: 'PRIVATE_NOTE_MUST_NOT_LEAK',
      trustLevel: 3,
      syncs: [
        {
          writeUrl: 'https://old.example.org/sync.php',
          readUrl: 'https://old.example.org/data',
          slotId: '11'.repeat(32),
          dropPub: 'aa'.repeat(32),
          status: 'revoked',
          failCount: 0,
          replacement: {
            writeUrl: 'https://new.example.org/sync.php',
            readUrl: 'https://new.example.org/data',
            dropPub: 'bb'.repeat(32),
          },
        },
        {
          writeUrl: 'https://dead.example.org/sync.php',
          readUrl: 'https://dead.example.org/data',
          dropPub: 'cc'.repeat(32),
          status: 'revoked',
          failCount: 0,
        },
        {
          writeUrl: 'https://backup2.example.org/sync.php',
          readUrl: 'https://backup2.example.org/data',
          slotId: '22'.repeat(32),
          dropPub: 'dd'.repeat(32),
          status: 'active',
          failCount: 0,
        },
        {
          writeUrl: 'https://backup3.example.org/sync.php',
          readUrl: 'https://backup3.example.org/data',
          dropPub: 'ee'.repeat(32),
          status: 'active',
          failCount: 0,
        },
        {
          writeUrl: 'https://backup4-over-cap.example.org/sync.php',
          readUrl: 'https://backup4-over-cap.example.org/data',
          dropPub: 'ff'.repeat(32),
          status: 'active',
          failCount: 0,
        },
      ],
    };

    render(
      <UiModeProvider initialMode="simple">
        <ContactViewDialog
          contact={contactWithSecretsAndRevoked}
          onClose={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
        />
      </UiModeProvider>,
    );

    fireEvent.click(screen.getByTestId('contact-view-share-button'));

    await waitFor(() => {
      expect(copyToClipboard).toHaveBeenCalledTimes(1);
    });
    const copiedShareUri = vi.mocked(copyToClipboard).mock.calls[0][0];
    expect(copiedShareUri.startsWith('https://hmon.me/contact#')).toBe(true);
    const copiedUri = normalizeShareLink(copiedShareUri);
    expect(copiedUri).not.toBeNull();
    expect(copiedUri!.startsWith('humoco://contact?')).toBe(true);
    const params = new URLSearchParams(copiedUri!.slice('humoco://contact?'.length));
    expect(params.get('did')).toBe(baseContact.did);
    expect(params.get('name')).toBe('Clara Berg');
    expect(params.getAll('sync')).toEqual([
      'new.example.org',
      'backup2.example.org',
      'backup3.example.org',
    ]);
    expect(params.has('pt')).toBe(false);
    expect(params.has('ps')).toBe(false);
    expect(copiedUri).not.toContain('PRIVATE_NOTE_MUST_NOT_LEAK');
    expect(copiedUri).not.toContain('old.example.org');
    expect(copiedUri).not.toContain('dead.example.org');
    expect(copiedUri).not.toContain('backup4-over-cap.example.org');
    await waitFor(() => {
      expect(screen.getByTestId('contact-view-share-button')).toHaveTextContent(/Copied|Kopiert/i);
    });
  });

  it('shows share button for offline contacts without syncs and omits placeholder name', async () => {
    const unnamedOffline: Contact = {
      did: baseContact.did,
      profile: { id: baseContact.did },
      trustLevel: 1,
      tags: [],
      notes: '',
      syncs: [],
      addedAt: '2026-01-01',
    };

    render(
      <UiModeProvider initialMode="simple">
        <ContactViewDialog
          contact={unnamedOffline}
          onClose={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
        />
      </UiModeProvider>,
    );

    fireEvent.click(screen.getByTestId('contact-view-share-button'));
    await waitFor(() => {
      expect(copyToClipboard).toHaveBeenCalledTimes(1);
    });
    const copiedShareUri = vi.mocked(copyToClipboard).mock.calls[0][0];
    expect(copiedShareUri.startsWith('https://hmon.me/contact#')).toBe(true);
    const copiedUri = normalizeShareLink(copiedShareUri)!;
    const params = new URLSearchParams(copiedUri.slice('humoco://contact?'.length));
    expect(params.get('did')).toBe(baseContact.did);
    expect(params.has('name')).toBe(false);
    expect(params.getAll('sync')).toEqual([]);
  });

  it('does not show copied confirmation when clipboard write fails', async () => {
    vi.mocked(copyToClipboard).mockResolvedValueOnce(false);
    render(
      <UiModeProvider initialMode="simple">
        <ContactViewDialog
          contact={baseContact}
          onClose={vi.fn()}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
        />
      </UiModeProvider>,
    );

    const shareBtn = screen.getByTestId('contact-view-share-button');
    fireEvent.click(shareBtn);
    await waitFor(() => {
      expect(copyToClipboard).toHaveBeenCalledTimes(1);
    });
    expect(shareBtn).not.toHaveTextContent(/Copied|Kopiert/i);
    expect(shareBtn).toHaveTextContent(/Share contact|Kontakt teilen/i);
  });
});
