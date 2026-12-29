import { render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { UiModeProvider } from '../../../context/UiModeContext';
import type { FrontendMyMarketProfile } from '../../../types';
import { MarketplaceModals } from '../MarketplaceModals';

function createProfile(mediaMaxCount: number, mediaUsedCount: number): FrontendMyMarketProfile {
  return {
    profile: {
      id: 'did:key:z6MkuSeller',
      firstName: 'Alice',
    },
    visibility: {
      name: 'everyone',
      organization: 'nobody',
      community: 'nobody',
      city: 'nobody',
      url: 'nobody',
      picture: 'nobody',
      street: 'nobody',
      email: 'nobody',
      phone: 'nobody',
      coordinates: 'nobody',
      gender: 'nobody',
    },
    skills: [],
    ads: [],
    maxHops: 2,
    validityYears: 1,
    allowInquiries: true,
    published: true,
    qrIsPartial: false,
    mediaMaxBytes: 102400,
    mediaMaxCount,
    mediaUsedCount,
  };
}

function renderCreateAdModal(profile: FrontendMyMarketProfile, activePublishedMyAdsCount: number) {
  return render(
    <UiModeProvider initialMode="expert">
      <MarketplaceModals
        myProfile={profile}
        currentProfile={profile}
        activePublishedMyAdsCount={activePublishedMyAdsCount}
        isCreateAdOpen={true}
        editingAd={null}
        renewingAd={null}
        isProfileEditorOpen={false}
        isShareModalOpen={false}
        isImportModalOpen={false}
        isPublishPromptOpen={false}
        onCloseAdEditor={vi.fn()}
        onSaveAd={vi.fn()}
        onCloseRenewModal={vi.fn()}
        onRenewAd={vi.fn()}
        onCloseProfileEditor={vi.fn()}
        onSaveProfile={vi.fn()}
        onCloseShareModal={vi.fn()}
        onCloseImportModal={vi.fn()}
        onCancelPublishPrompt={vi.fn()}
        onConfirmPublishAndAd={vi.fn()}
        onNavigate={vi.fn()}
      />
    </UiModeProvider>
  );
}

describe('MarketplaceModals', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('decouples ad limit from mediaMaxCount when mediaMaxCount is lower than 10', () => {
    renderCreateAdModal(createProfile(4, 2), 5);

    expect(screen.getByTestId('ad-publish-now-checkbox')).toBeEnabled();
    expect(
      screen.queryByText(/Limit von \d+ aktiven Inseraten erreicht|limit of \d+ active ads/i)
    ).not.toBeInTheDocument();
    expect(screen.getByTestId('media-quota-badge')).toHaveTextContent(
      /2 von 4 Bildern belegt|2 of 4 images used/i
    );
  });

  it('enforces the 10-ad limit even when mediaMaxCount is higher', () => {
    renderCreateAdModal(createProfile(16, 2), 10);

    expect(screen.getByTestId('ad-publish-now-checkbox')).toBeDisabled();
    expect(
      screen.getByText(/Limit von 10 aktiven Inseraten erreicht|limit of 10 active ads/i)
    ).toBeInTheDocument();
    expect(screen.getByTestId('media-quota-badge')).toHaveTextContent(
      /2 von 16 Bildern belegt|2 of 16 images used/i
    );
  });
});
