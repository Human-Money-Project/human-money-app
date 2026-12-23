import { render, screen, fireEvent } from '@testing-library/react';
import { describe, it, expect, vi } from 'vitest';
import { UiModeProvider } from '../../../context/UiModeContext';
import { ContactViewDialog } from '../ContactViewDialog';
import type { Contact } from '../../../types';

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
    expect(screen.getByTestId('tech-id-value')).toHaveTextContent('did:key:z6Mk…ta2doK');
    expect(screen.getByText('postbox.example.org')).toBeInTheDocument();
    expect(screen.getByText('Trifft sich freitags.')).toBeInTheDocument();
    expect(screen.getByText(/Friends|Freunde/)).toBeInTheDocument();
  });
});
