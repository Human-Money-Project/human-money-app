import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { Contact } from '../../../types';
import { ContactGroupModal } from '../ContactGroupModal';
import { RecipientSelector } from '../../send/RecipientSelector';
import { GuardianSetupModal } from '../../auth/GuardianSetupModal';

const stableT = (key: string, optsOrFallback?: string | Record<string, unknown>) => {
    if (typeof optsOrFallback === 'string') return optsOrFallback;
    if (optsOrFallback && typeof optsOrFallback.defaultValue === 'string') {
        return optsOrFallback.defaultValue;
    }
    return key;
};
vi.mock('react-i18next', () => ({
    useTranslation: () => ({ t: stableT }),
}));

const mockGetContacts = vi.fn();
vi.mock('../../../services/contactService', () => ({
    contactService: {
        getContacts: () => mockGetContacts(),
    },
}));

vi.mock('../../../services/profileService', () => ({
    profileService: {
        checkReputation: vi.fn().mockResolvedValue({ trusted: true }),
    },
}));

vi.mock('../../../hooks/useContactResolver', () => ({
    useContactResolver: () => ({
        resolveIdentity: (did: string) => did,
        contacts: [],
    }),
}));

function makeContact(overrides: Partial<Contact> & { did: string }): Contact {
    return {
        profile: { id: overrides.did, firstName: 'Bob', lastName: 'Muster' },
        tags: [],
        addedAt: '2026-01-01T00:00:00Z',
        ...overrides,
    };
}

describe('Contact grouping UI contracts', () => {
    beforeEach(() => {
        vi.clearAllMocks();
    });

    it('asks for explicit trust copy when linking an unrated contact to a rated target', async () => {
        const source = makeContact({
            did: 'did:key:z6MkVault1111111111',
            profile: { id: 'did:key:z6MkVault1111111111', firstName: 'Bob', lastName: 'Tresor' },
            trustLevel: 0,
        });
        const target = makeContact({
            did: 'did:key:z6MkPhone2222222222',
            profile: { id: 'did:key:z6MkPhone2222222222', firstName: 'Bob', lastName: 'Muster' },
            trustLevel: 3,
        });
        const onConfirm = vi.fn().mockResolvedValue(undefined);

        render(
            <ContactGroupModal
                isOpen={true}
                sourceContact={source}
                allContacts={[source, target]}
                onClose={vi.fn()}
                onConfirm={onConfirm}
            />,
        );

        fireEvent.change(screen.getByTestId('group-source-label-input'), {
            target: { value: 'Tresor' },
        });
        fireEvent.change(screen.getByTestId('group-target-label-input'), {
            target: { value: 'Handy' },
        });
        fireEvent.click(screen.getByTestId('group-modal-continue'));

        expect(screen.getByTestId('group-trust-keep-separate')).toBeInTheDocument();
        expect(screen.getByTestId('group-trust-copy-btn')).toBeInTheDocument();

        fireEvent.click(screen.getByTestId('group-trust-keep-separate'));
        await waitFor(() => {
            expect(onConfirm).toHaveBeenCalledWith({
                sourceDid: source.did,
                targetDid: target.did,
                groupName: 'Bob Muster',
                sourceLabel: 'Tresor',
                targetLabel: 'Handy',
                copyTrustFromTarget: false,
            });
        });
    });

    it('shows merge warning and skips trust prompt when merging two existing groups', async () => {
        const g1a = makeContact({
            did: 'did:key:z6MkG1A111111111111',
            groupId: 'g1',
            groupName: 'Bob Privat',
            trustLevel: 0,
        });
        const g1b = makeContact({
            did: 'did:key:z6MkG1B111111111111',
            groupId: 'g1',
            groupName: 'Bob Privat',
            trustLevel: 2,
        });
        const g2a = makeContact({
            did: 'did:key:z6MkG2A222222222222',
            groupId: 'g2',
            groupName: 'Bäckerei Müller',
            trustLevel: 3,
        });
        const g2b = makeContact({
            did: 'did:key:z6MkG2B222222222222',
            groupId: 'g2',
            groupName: 'Bäckerei Müller',
            trustLevel: 1,
        });
        const onConfirm = vi.fn().mockResolvedValue(undefined);

        render(
            <ContactGroupModal
                isOpen={true}
                sourceContact={g1a}
                allContacts={[g1a, g1b, g2a, g2b]}
                onClose={vi.fn()}
                onConfirm={onConfirm}
            />,
        );

        expect(screen.getByTestId('group-merge-warning')).toBeInTheDocument();
        expect(screen.getByTestId('group-merge-warning')).toHaveTextContent('4 Konten');

        fireEvent.click(screen.getByTestId('group-modal-continue'));
        await waitFor(() => {
            expect(onConfirm).toHaveBeenCalledWith(
                expect.objectContaining({
                    sourceDid: g1a.did,
                    targetDid: g2a.did,
                    copyTrustFromTarget: false,
                }),
            );
        });
    });

    it('keeps RecipientSelector flat and matches account labels in search', () => {
        const phone = makeContact({
            did: 'did:key:z6MkPhone1111111111',
            groupId: 'g-bob',
            groupName: 'Bob Muster',
            accountLabel: 'Handy',
        });
        const vault = makeContact({
            did: 'did:key:z6MkVault2222222222',
            groupId: 'g-bob',
            groupName: 'Bob Muster',
            accountLabel: 'Tresor',
        });
        const onSelectContact = vi.fn();

        render(
            <RecipientSelector
                recipientId=""
                onRecipientChange={vi.fn()}
                onSelectContact={onSelectContact}
                contacts={[phone, vault]}
                trustStatus={{ resolved: 'unknown' }}
                recipientError={false}
                onClearRecipient={vi.fn()}
            />,
        );

        expect(screen.getByText('Bob Muster · Handy')).toBeInTheDocument();
        expect(screen.getByText('Bob Muster · Tresor')).toBeInTheDocument();

        const input = screen.getByRole('textbox');
        fireEvent.change(input, { target: { value: 'Tresor' } });

        expect(screen.queryByText('Bob Muster · Handy')).not.toBeInTheDocument();
        expect(screen.getByText('Bob Muster · Tresor')).toBeInTheDocument();
    });

    it('warns in GuardianSetupModal when two accounts from the same local group are selected', async () => {
        const phone = makeContact({
            did: 'did:key:z6MkPhone1111111111',
            groupId: 'g-bob',
            groupName: 'Bob Muster',
            accountLabel: 'Handy',
            trustLevel: 3,
        });
        const vault = makeContact({
            did: 'did:key:z6MkVault2222222222',
            groupId: 'g-bob',
            groupName: 'Bob Muster',
            accountLabel: 'Tresor',
            trustLevel: 3,
        });
        const maria = makeContact({
            did: 'did:key:z6MkMaria3333333333',
            profile: { id: 'did:key:z6MkMaria3333333333', firstName: 'Maria' },
            trustLevel: 3,
        });
        const lukas = makeContact({
            did: 'did:key:z6MkLukas4444444444',
            profile: { id: 'did:key:z6MkLukas4444444444', firstName: 'Lukas' },
            trustLevel: 3,
        });
        mockGetContacts.mockResolvedValue([phone, vault, maria, lukas]);

        render(<GuardianSetupModal isOpen={true} onClose={vi.fn()} />);

        await waitFor(() => {
            expect(screen.getByTestId(`select-contact-${phone.did}`)).toBeInTheDocument();
        });

        // With 4 contacts nothing is preselected; selecting both Bob accounts must trigger the warning.
        expect(screen.queryByTestId('guardian-duplicate-person-warning')).not.toBeInTheDocument();
        fireEvent.click(screen.getByTestId(`select-contact-${phone.did}`));
        fireEvent.click(screen.getByTestId(`select-contact-${vault.did}`));

        await waitFor(() => {
            expect(screen.getByTestId('guardian-duplicate-person-warning')).toBeInTheDocument();
        });
        expect(screen.getByTestId('guardian-duplicate-person-warning')).toHaveTextContent(
            'Bob Muster',
        );
    });

    it('preserves existing group name when adding an ungrouped contact and keeps modal open on error', async () => {
        const g1a = makeContact({
            did: 'did:key:z6MkG1A111111111111',
            groupId: 'g1',
            groupName: 'Bob Familie',
            trustLevel: 2,
        });
        const g1b = makeContact({
            did: 'did:key:z6MkG1B111111111111',
            groupId: 'g1',
            groupName: 'Bob Familie',
            trustLevel: 1,
        });
        const single = makeContact({
            did: 'did:key:z6MkShop33333333333',
            profile: { id: 'did:key:z6MkShop33333333333', organization: 'Laden' },
            trustLevel: 0,
        });
        const onClose = vi.fn();
        const onConfirm = vi.fn().mockRejectedValue(new Error('save failed'));

        render(
            <ContactGroupModal
                isOpen={true}
                sourceContact={g1a}
                allContacts={[g1a, g1b, single]}
                onClose={onClose}
                onConfirm={onConfirm}
            />,
        );

        expect(screen.getByTestId('group-name-input')).toHaveValue('Bob Familie');
        fireEvent.click(screen.getByTestId('group-modal-continue'));

        await waitFor(() => {
            expect(screen.getByTestId('group-modal-error')).toBeInTheDocument();
        });
        expect(onClose).not.toHaveBeenCalled();
    });
});
