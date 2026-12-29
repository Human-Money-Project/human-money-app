import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { MyProfileCard } from '../MyProfileCard';
import { FrontendMyMarketProfile } from '../../../types';
import { useSession } from '../../../context/SessionContext';
import { marketService } from '../../../services/marketService';

vi.mock('../../../context/SessionContext', () => ({
  useSession: vi.fn(),
}));

const baseVisibility = {
  name: 'everyone' as const,
  organization: 'everyone' as const,
  community: 'everyone' as const,
  city: 'everyone' as const,
  street: 'contacts' as const,
  email: 'contacts' as const,
  phone: 'contacts' as const,
  coordinates: 'everyone' as const,
  gender: 'nobody' as const,
  url: 'everyone' as const,
  picture: 'everyone' as const,
};

describe('MyProfileCard Component', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    (useSession as unknown as ReturnType<typeof vi.fn>).mockReturnValue({
      profileName: 'Local Wallet Name',
      userAvatarUrl: undefined,
      protectAction: vi.fn(),
    });
  });

  it('shows empty-card hint instead of spoofing session.profileName and opens editor when publishing an empty card', () => {
    const onEdit = vi.fn();
    const onTogglePublished = vi.fn().mockResolvedValue(undefined);
    const emptyCardProfile: FrontendMyMarketProfile = {
      profile: { id: 'did:key:z6MkEmpty' },
      visibility: baseVisibility,
      skills: [],
      maxHops: 2,
      validityYears: 2,
      allowInquiries: true,
      published: false,
      qrIsPartial: false,
      ads: [],
    };

    render(
      <MyProfileCard
        myProfile={emptyCardProfile}
        onEdit={onEdit}
        onTogglePublished={onTogglePublished}
      />
    );

    expect(screen.queryByText('Local Wallet Name')).not.toBeInTheDocument();
    expect(screen.getByText(/Visitenkarte noch leer|Business card is still empty/i)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('my-card-publish-checkbox'));
    expect(onTogglePublished).not.toHaveBeenCalled();
    expect(onEdit).toHaveBeenCalledTimes(1);
  });

  it('shows draft-ad empty-card hint when profile card has only unpublished draft ads', () => {
    const nowSecs = Math.floor(Date.now() / 1000);
    const draftOnlyProfile: FrontendMyMarketProfile = {
      profile: { id: 'did:key:z6MkEmpty' },
      visibility: baseVisibility,
      skills: [],
      maxHops: 2,
      validityYears: 2,
      allowInquiries: true,
      published: false,
      qrIsPartial: false,
      ads: [
        {
          id: 'draft-1',
          kind: 'offer',
          title: 'Bio-Äpfel',
          text: 'Frisch aus dem Garten',
          publishedAt: nowSecs - 60,
          expiresAt: nowSecs + 86400 * 30,
          allowInquiries: true,
          published: false,
          status: 'draft',
          daysLeft: 30,
        },
      ],
    };

    render(
      <MyProfileCard
        myProfile={draftOnlyProfile}
        onEdit={vi.fn()}
        onTogglePublished={vi.fn().mockResolvedValue(undefined)}
      />
    );

    expect(
      screen.getByText(/Entwurfs-Inserat veröffentlichen|publish your draft ad/i)
    ).toBeInTheDocument();
  });

  it('shows visible error alert and working Retry button when loading own profile card fails', async () => {
    const recoveredProfile: FrontendMyMarketProfile = {
      profile: { id: 'did:key:z6MkAlice', firstName: 'Alice' },
      visibility: baseVisibility,
      skills: [],
      maxHops: 2,
      validityYears: 2,
      allowInquiries: true,
      published: false,
      qrIsPartial: false,
      ads: [],
    };
    const spy = vi
      .spyOn(marketService, 'getMyMarketProfile')
      .mockRejectedValueOnce(new Error('backend read failed'))
      .mockResolvedValueOnce(recoveredProfile);

    try {
      render(<MyProfileCard />);

      const errorAlert = await screen.findByTestId('my-profile-card-error');
      expect(errorAlert).toBeInTheDocument();

      const retryBtn = screen.getByTestId('my-profile-card-retry-btn');
      fireEvent.click(retryBtn);

      await waitFor(() => {
        expect(screen.queryByTestId('my-profile-card-error')).not.toBeInTheDocument();
        expect(screen.getByText('Alice')).toBeInTheDocument();
      });
      expect(spy).toHaveBeenCalledTimes(2);
    } finally {
      spy.mockRestore();
    }
  });

  it('hides preview button on empty card, opens standalone preview modal on non-empty card, and closes preview before opening editor', () => {
    const onEdit = vi.fn();
    const emptyCardProfile: FrontendMyMarketProfile = {
      profile: { id: 'did:key:z6MkEmpty' },
      visibility: baseVisibility,
      skills: [],
      maxHops: 2,
      validityYears: 2,
      allowInquiries: true,
      published: false,
      qrIsPartial: false,
      ads: [],
    };

    const { rerender } = render(
      <MyProfileCard myProfile={emptyCardProfile} onEdit={onEdit} />
    );
    expect(screen.queryByTestId('my-card-preview-btn')).not.toBeInTheDocument();

    const filledProfile: FrontendMyMarketProfile = {
      ...emptyCardProfile,
      profile: { id: 'did:key:z6MkAlice', firstName: 'Alice', lastName: 'Muster' },
      skills: [{ title: 'Reparatur', text: 'Erste Zeile\nZweite Zeile' }],
      published: true,
    };

    rerender(<MyProfileCard myProfile={filledProfile} onEdit={onEdit} />);
    const previewBtn = screen.getByTestId('my-card-preview-btn');
    fireEvent.click(previewBtn);

    const previewBody = screen.getByTestId('my-card-preview-modal-body');
    expect(previewBody).toBeInTheDocument();
    expect(previewBody).toHaveTextContent('Alice Muster');
    expect(previewBody).toHaveTextContent('Reparatur');
    expect(previewBody).toHaveTextContent('Erste Zeile');
    expect(previewBody).toHaveTextContent('Zweite Zeile');

    fireEvent.click(screen.getByTestId('preview-modal-edit-btn'));
    expect(screen.queryByTestId('my-card-preview-modal-body')).not.toBeInTheDocument();
    expect(onEdit).toHaveBeenCalledTimes(1);
  });
});
