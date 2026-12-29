import { render, screen } from '@testing-library/react';
import { describe, it, expect } from 'vitest';
import { WotTrustCircleCard } from '../WotTrustCircleCard';
import type { WotSummaryDto } from '../../../types';

const BASE_SUMMARY: WotSummaryDto = {
  ratedContactsCount: 0,
  verifiedHumansCount: 2,
  closeConfidantsCount: 0,
  friendsCount: 0,
  acquaintancesCount: 0,
  extendedReachableCount: 0,
  friendsOfFriendsCount: 0,
  furtherReachableCount: 0,
  reachableNetworkCount: 0,
  importedPeerListsCount: 0,
  ownListMaxHops: 2,
  providerFiltersCount: 0,
};

describe('WotTrustCircleCard', () => {
  it('shows the 3-line everyday example when contacts exist but directTrusted is 0, and hides it once >= 1 contact is trusted', () => {
    const { rerender } = render(
      <WotTrustCircleCard wotSummary={BASE_SUMMARY} contactsCount={2} defaultOpen={true} />,
    );

    const example = screen.getByTestId('wot-trust-circle-empty-example');
    expect(example).toBeInTheDocument();
    expect(example.textContent).toMatch(/Anna/i);

    rerender(
      <WotTrustCircleCard
        wotSummary={{ ...BASE_SUMMARY, ratedContactsCount: 1, acquaintancesCount: 1, reachableNetworkCount: 1 }}
        contactsCount={2}
        defaultOpen={true}
      />,
    );

    expect(screen.queryByTestId('wot-trust-circle-empty-example')).not.toBeInTheDocument();
  });
});
