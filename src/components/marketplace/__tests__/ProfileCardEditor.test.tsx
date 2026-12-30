import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { ProfileCardEditor, detectCardPreset } from '../ProfileCardEditor';
import { UiModeProvider } from '../../../context/UiModeContext';
import { FrontendMyMarketProfile } from '../../../types';
import { geocodeAddress } from '../../../utils/geoUtils';

vi.mock('../../../utils/geoUtils', async () => {
  const actual = await vi.importActual<typeof import('../../../utils/geoUtils')>('../../../utils/geoUtils');
  return {
    ...actual,
    getCurrentLocation: vi.fn().mockResolvedValue('52.520008, 13.404954'),
    geocodeAddress: vi.fn().mockResolvedValue('48.137154, 11.576124'),
  };
});

vi.mock('../../../utils/imageCompression', async () => {
  return {
    compressAvatarToWebpDataUri: vi.fn().mockResolvedValue('data:image/webp;base64,mockavataruri'),
    compressAdImageToWebpDataUri: vi.fn().mockResolvedValue('data:image/webp;base64,mockaduri'),
  };
});

describe('ProfileCardEditor Component', () => {
  const mockMyProfile: FrontendMyMarketProfile = {
    profile: {
      id: 'did:key:z6MkuSelf',
      firstName: 'Max',
      lastName: 'Mustermann',
      organization: 'Mustermann Holz',
      community: 'Zimmerer e.V.',
      address: {
        street: 'Waldweg 1',
        zipCode: '12345',
        city: 'Holzhausen',
        country: 'DE',
      },
      email: 'max@holz.de',
      phone: '+49170123456',
      url: 'https://holz-mustermann.de',
    },
    visibility: {
      name: 'everyone',
      organization: 'everyone',
      community: 'everyone',
      city: 'everyone',
      url: 'everyone',
      picture: 'everyone',
      street: 'contacts',
      email: 'contacts',
      phone: 'contacts',
      coordinates: 'contacts',
      gender: 'contacts',
    },
    skills: [
      {
        title: 'Möbelbau',
        text: 'Tische und Stühle nach Maß',
        pricing: '50 Minuto / Std',
      },
    ],
    ads: [],
    maxHops: 2,
    allowInquiries: true,
    published: true,
    qrIsPartial: false,
  };

  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
  });

  it('renders editor form with all profile fields and presets in Simple mode', async () => {
    const onSave = vi.fn();
    const onClose = vi.fn();

    render(
      <ProfileCardEditor
        isOpen={true}
        onClose={onClose}
        myProfile={mockMyProfile}
        onSave={onSave}
      />
    );

    expect(screen.getByRole('heading', { level: 2, name: /Visitenkarte bearbeiten|Edit business card/i })).toBeInTheDocument();

    // Check prefilled inputs
    expect(screen.getByDisplayValue('Max')).toBeInTheDocument();
    expect(screen.getByDisplayValue('Mustermann')).toBeInTheDocument();
    expect(screen.getByDisplayValue('Mustermann Holz')).toBeInTheDocument();
    expect(screen.getByDisplayValue('Möbelbau')).toBeInTheDocument();

    // Simple mode starts collapsed to a 1-line summary bar for an already-published card
    expect(screen.queryByTestId('card-sharing-options-panel')).not.toBeInTheDocument();
    expect(screen.getByTestId('card-sharing-summary-text')).toBeInTheDocument();
    fireEvent.click(screen.getByTestId('toggle-sharing-options-btn'));

    // Simple mode shows the 2 clear over-hops options (no 'private' button) and quiet read-only badges
    expect(screen.queryByTestId('preset-option-private')).not.toBeInTheDocument();
    expect(screen.getByTestId('preset-option-local')).toBeInTheDocument();
    expect(screen.getByTestId('preset-option-business')).toBeInTheDocument();
    expect(screen.queryByTestId('visibility-btn-name')).not.toBeInTheDocument();
    expect(screen.getByTestId('field-badge-email')).toHaveTextContent(/nicht weitergereicht|not forwarded/i);
    expect(screen.getByTestId('field-badge-phone')).toHaveTextContent(/nicht weitergereicht|not forwarded/i);
    // Existing street: 'contacts' is preserved honestly (not silently overwritten to 'nobody')
    expect(screen.getByTestId('field-badge-street')).toHaveTextContent(/nicht weitergereicht|not forwarded/i);

    // Check live preview has Max Mustermann
    expect(screen.getByText('Max Mustermann')).toBeInTheDocument();

    // Submit form
    const saveBtn = screen.getByRole('button', { name: /^Speichern$|^Save$/i });
    fireEvent.click(saveBtn);

    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
        profile: expect.objectContaining({
          firstName: 'Max',
          lastName: 'Mustermann',
          organization: 'Mustermann Holz',
        }),
        visibility: expect.objectContaining({
          name: 'everyone',
          organization: 'everyone',
          street: 'contacts',
        }),
        skills: expect.arrayContaining([
          expect.objectContaining({ title: 'Möbelbau', isRemote: false }),
        ]),
        validityYears: 2,
      }));
    });
  });

  it('applies business preset and keeps street local (nobody) by default', async () => {
    const onSave = vi.fn();

    render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={{
          ...mockMyProfile,
          visibility: {
            name: 'contacts',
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
        }}
        onSave={onSave}
      />
    );

    fireEvent.click(screen.getByTestId('toggle-sharing-options-btn'));
    const presetBtn = screen.getByTestId('preset-option-business');
    fireEvent.click(presetBtn);

    // Save
    const saveBtn = screen.getByRole('button', { name: /^Speichern$|^Save$/i });
    fireEvent.click(saveBtn);

    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
        visibility: expect.objectContaining({
          organization: 'everyone',
          email: 'everyone',
          phone: 'everyone',
          url: 'everyone',
          street: 'nobody',
          gender: 'nobody',
        }),
      }));
    });
  });

  it('adds and removes skills up to 8 max', () => {
    render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={mockMyProfile}
        onSave={vi.fn()}
      />
    );

    // Add skill
    const addSkillBtn = screen.getByRole('button', { name: /Fähigkeit hinzufügen|Add skill/i });
    fireEvent.click(addSkillBtn);

    const inputs = screen.getAllByPlaceholderText(/Fähigkeit \(z\. B\. Holzarbeiten|Skill \(e\.g\./i);
    expect(inputs.length).toBe(2);

    // Remove first skill
    const deleteBtns = screen.getAllByRole('button', { name: /Fähigkeit entfernen|Remove skill/i });
    fireEvent.click(deleteBtns[0]);

    const remainingInputs = screen.getAllByPlaceholderText(/Fähigkeit \(z\. B\. Holzarbeiten|Skill \(e\.g\./i);
    expect(remainingInputs.length).toBe(1);
  });

  it('supports GPS location lookup, guards public precision >= ~1 km, and restricts street off everyone in Expert mode', async () => {
    const onSave = vi.fn();
    render(
      <UiModeProvider initialMode="expert">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{
            ...mockMyProfile,
            profile: { ...mockMyProfile.profile, coordinates: undefined },
            visibility: { ...mockMyProfile.visibility, coordinates: 'nobody', street: 'contacts' },
          }}
          onSave={onSave}
        />
      </UiModeProvider>
    );

    // Recommended hint should be shown when coordinates are empty
    expect(screen.getByTestId('coordinates-recommended-hint')).toBeInTheDocument();

    // Options 3 and 4 (~100 m / ~10 m) are NOT disabled (Option B)
    const precisionSelect = screen.getByTestId('coord-precision-select') as HTMLSelectElement;
    expect(precisionSelect.querySelector('option[value="3"]')).not.toBeDisabled();
    expect(precisionSelect.querySelector('option[value="4"]')).not.toBeDisabled();

    // Clicking GPS when visibility is 'nobody' MUST preserve 'nobody' (never flip silently to 'everyone')
    const gpsBtn = screen.getByTestId('fetch-gps-btn');
    fireEvent.click(gpsBtn);

    await screen.findByDisplayValue('52.52, 13.40');
    expect(screen.getByTestId('visibility-btn-coordinates')).toHaveTextContent(/Lokal|Local/i);
    // Recommended hint stays shown while coordinates are local ('nobody')
    expect(screen.getByTestId('coordinates-recommended-hint')).toBeInTheDocument();

    // Switching coordinate visibility from 'nobody' -> 'everyone' keeps coords coarse; hint disappears
    fireEvent.click(screen.getByTestId('visibility-btn-coordinates'));
    expect(screen.getByTestId('visibility-btn-coordinates')).toHaveTextContent(/Alle|Everyone/i);
    expect(screen.queryByTestId('coordinates-recommended-hint')).not.toBeInTheDocument();

    // Option B: Choosing precision 3 while 'everyone' auto-switches visibility to 'contacts' ('Nur direkt') and shows notice
    fireEvent.change(precisionSelect, { target: { value: '3' } });
    expect(screen.getByTestId('visibility-btn-coordinates')).toHaveTextContent(/Nur direkt|Direct only/i);
    expect(screen.getByTestId('coord-auto-switch-notice')).toBeInTheDocument();
    // Preserves raw GPS digits (52.520008, 13.404954 -> 52.520, 13.405) instead of re-rounding from 52.52, 13.40
    expect(screen.getByDisplayValue('52.520, 13.405')).toBeInTheDocument();

    // Street visibility button cycles only direct <-> local (never everyone)
    const streetBtn = screen.getByTestId('visibility-btn-street');
    expect(streetBtn).toHaveTextContent(/Nur direkt|Direct only/i);
    fireEvent.click(streetBtn);
    expect(streetBtn).toHaveTextContent(/Lokal|Local/i);
    fireEvent.click(streetBtn);
    expect(streetBtn).toHaveTextContent(/Nur direkt|Direct only/i);
  });

  it('supports toggling isRemote on skills', async () => {
    const onSave = vi.fn();
    render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={mockMyProfile}
        onSave={onSave}
      />
    );

    const remoteCheckbox = screen.getByTestId('skill-remote-checkbox-0');
    expect(remoteCheckbox).not.toBeChecked();
    fireEvent.click(remoteCheckbox);
    expect(remoteCheckbox).toBeChecked();

    const saveBtn = screen.getByRole('button', { name: /^Speichern$|^Save$/i });
    fireEvent.click(saveBtn);

    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
        skills: [
          expect.objectContaining({
            title: 'Möbelbau',
            isRemote: true,
          }),
        ],
      }));
    });
  });

  it('supports avatar upload via avatar-file-input and removal via avatar-remove-btn', async () => {
    const onSave = vi.fn();
    render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={mockMyProfile}
        onSave={onSave}
      />
    );

    // Initial avatar input is present
    const fileInput = screen.getByTestId('avatar-file-input');
    expect(fileInput).toBeInTheDocument();

    // Trigger file change
    const dummyFile = new File(['dummy content'], 'avatar.jpg', { type: 'image/jpeg' });
    fireEvent.change(fileInput, { target: { files: [dummyFile] } });

    // Wait for remove button to appear when pictureUrl is set
    const removeBtn = await screen.findByTestId('avatar-remove-btn');
    expect(removeBtn).toBeInTheDocument();

    // Click remove button
    fireEvent.click(removeBtn);
    expect(screen.queryByTestId('avatar-remove-btn')).not.toBeInTheDocument();

    // Save and verify pictureUrl is undefined
    const saveBtn = screen.getByRole('button', { name: /^Speichern$|^Save$/i });
    fireEvent.click(saveBtn);

    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
        profile: expect.objectContaining({
          pictureUrl: undefined,
        }),
      }));
    });
  });

  it('distinguishes ~1 km coarse geocoding privacy, 1-click hide city/ZIP, and precise OSM notice', async () => {
    const geoModule = await import('../../../utils/geoUtils');
    const geocodeMock = vi.mocked(geoModule.geocodeAddress);
    geocodeMock.mockClear();

    const onSave = vi.fn();
    render(
      <UiModeProvider initialMode="expert">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={mockMyProfile}
          onSave={onSave}
        />
      </UiModeProvider>
    );

    // ~1 km mode shows coarse inaccuracy hint and coarse OSM note
    expect(screen.getByTestId('coord-coarse-osm-note')).toBeInTheDocument();
    expect(screen.getByTestId('coord-coarse-hint')).toBeInTheDocument();
    expect(screen.queryByTestId('coord-osm-precise-notice')).not.toBeInTheDocument();

    // Clicking geocode in ~1 km mode must NOT send street or houseNumber
    fireEvent.click(screen.getByTestId('geocode-address-btn'));
    await waitFor(() => {
      expect(geocodeMock).toHaveBeenCalledWith(
        { zipCode: '12345', city: 'Holzhausen', country: 'DE' },
        2,
        { coarseOnly: true },
      );
    });

    // Once coordinates are set, 1-click button hides PLZ & Ort (visibility.city = 'nobody')
    const hideBtn = await screen.findByTestId('hide-city-zip-btn');
    fireEvent.click(hideBtn);

    // Switching to ~100 m precision shows OpenStreetMap street transfer notice and passes full address
    geocodeMock.mockClear();
    fireEvent.change(screen.getByTestId('coord-precision-select'), { target: { value: '3' } });
    expect(screen.getByTestId('coord-osm-precise-notice')).toBeInTheDocument();
    expect(screen.queryByTestId('coord-coarse-hint')).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId('geocode-address-btn'));
    await waitFor(() => {
      expect(geocodeMock).toHaveBeenCalledWith(
        mockMyProfile.profile.address,
        6,
        { coarseOnly: false },
      );
    });

    fireEvent.click(screen.getByRole('button', { name: /^Speichern$|^Save$/i }));
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(
        expect.objectContaining({
          visibility: expect.objectContaining({ city: 'nobody' }),
        }),
      );
    });
  });

  it('explicit Expert address geocode never sends street in ~1 km mode and save never runs silent background geocoding', async () => {
    const geoModule = await import('../../../utils/geoUtils');
    const geocodeMock = vi.mocked(geoModule.geocodeAddress);
    geocodeMock.mockClear();

    const onSave = vi.fn().mockResolvedValue(undefined);
    const { unmount } = render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={{
          ...mockMyProfile,
          visibility: { ...mockMyProfile.visibility, coordinates: 'nobody' },
        }}
        onSave={onSave}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: /^Speichern$|^Save$/i }));
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1));
    expect(geocodeMock).not.toHaveBeenCalled();

    unmount();
    render(
      <UiModeProvider initialMode="expert">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={mockMyProfile}
          onSave={onSave}
        />
      </UiModeProvider>
    );
    fireEvent.click(screen.getByTestId('geocode-address-btn'));
    await waitFor(() => {
      expect(geocodeMock).toHaveBeenCalledWith(
        { zipCode: '12345', city: 'Holzhausen', country: 'DE' },
        2,
        { coarseOnly: true },
      );
    });
    fireEvent.click(screen.getByRole('button', { name: /^Speichern$|^Save$/i }));
    await waitFor(() => expect(onSave).toHaveBeenCalledTimes(2));
  });

  it('S11-X1: blocks unsafe avatar URIs in ProfileCardMediaSection and ProfileCardPreview while rendering valid base64 image data URIs', () => {
    const { unmount: unmountHttps } = render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={{
          ...mockMyProfile,
          profile: {
            ...mockMyProfile.profile,
            pictureUrl: 'https://tracker.evil/avatar.png',
          },
        }}
        onSave={vi.fn()}
      />
    );
    expect(screen.queryAllByAltText('Avatar')).toHaveLength(0);
    unmountHttps();

    const { unmount: unmountSvg } = render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={{
          ...mockMyProfile,
          profile: {
            ...mockMyProfile.profile,
            pictureUrl: 'data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=',
          },
        }}
        onSave={vi.fn()}
      />
    );
    expect(screen.queryAllByAltText('Avatar')).toHaveLength(0);
    unmountSvg();

    render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={{
          ...mockMyProfile,
          profile: {
            ...mockMyProfile.profile,
            pictureUrl: 'data:image/webp;base64,UklGRkAAAABXRUJQ',
          },
        }}
        onSave={vi.fn()}
      />
    );
    expect(screen.getAllByAltText('Avatar')).toHaveLength(2);
  });

  it('S11-X2: profileService.saveProfile preserves validityYears and published state', async () => {
    const { marketService } = await import('../../../services/marketService');
    const { profileService } = await import('../../../services/profileService');

    const getSpy = vi.spyOn(marketService, 'getMyMarketProfile').mockResolvedValue({
      ...mockMyProfile,
      validityYears: 3,
      published: true,
    });
    const saveSpy = vi.spyOn(marketService, 'saveMyMarketProfile').mockResolvedValue({
      ...mockMyProfile,
      validityYears: 3,
      published: true,
    });

    try {
      await profileService.saveProfile({ id: 'did:key:z6MkuSelf', firstName: 'Moritz' }, 'pw123');
      expect(saveSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          validityYears: 3,
          published: true,
          profile: expect.objectContaining({ firstName: 'Moritz' }),
        }),
        'pw123',
      );
    } finally {
      getSpy.mockRestore();
      saveSpy.mockRestore();
    }
  });

  it('validates skill required title and length limits for title, text, and pricing', () => {
    const onSave = vi.fn();
    render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={{ ...mockMyProfile, skills: [{ title: 'Init' }] }}
        onSave={onSave}
      />
    );

    const titleInput = screen.getByTestId('skill-title-0');
    const textInput = screen.getByTestId('skill-text-0');
    const pricingInput = screen.getByTestId('skill-pricing-0');
    const form = document.getElementById('profile-card-editor-form')!;

    fireEvent.change(titleInput, { target: { value: '   ' } });
    fireEvent.submit(form);
    expect(screen.getByText(/Titel der Fähigkeit ist erforderlich|Skill title is required|Jede Fähigkeit benötigt einen Titel/i)).toBeInTheDocument();

    fireEvent.change(titleInput, { target: { value: 'S'.repeat(61) } });
    fireEvent.submit(form);
    expect(screen.getByText(/maximal 60 Zeichen|not exceed 60 characters/i)).toBeInTheDocument();

    fireEvent.change(titleInput, { target: { value: 'Gültig' } });
    fireEvent.change(textInput, { target: { value: 'D'.repeat(401) } });
    fireEvent.submit(form);
    expect(screen.getByText(/maximal 400 Zeichen|not exceed 400 characters/i)).toBeInTheDocument();

    fireEvent.change(textInput, { target: { value: 'Zeile 1\nZeile 2' } });
    expect(screen.getByTestId('skill-text-counter-0')).toHaveTextContent('15 / 400');
    expect(textInput.tagName).toBe('TEXTAREA');
    expect(textInput).toHaveAttribute('maxLength', '400');

    fireEvent.change(textInput, { target: { value: 'Kurze Beschreibung' } });
    fireEvent.change(pricingInput, { target: { value: 'P'.repeat(41) } });
    fireEvent.submit(form);
    expect(screen.getByText(/Maximal 40 Zeichen erlaubt|Maximum 40 characters allowed/i)).toBeInTheDocument();

    expect(onSave).not.toHaveBeenCalled();
  });

  it('caps skills at 8 and supports moving skills up and down with edited text and pricing', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={{
          ...mockMyProfile,
          skills: [
            { title: 'Erste Fähigkeit', text: 'Alt 1', pricing: '10 Minuto' },
            { title: 'Zweite Fähigkeit', text: 'Alt 2', pricing: '20 Minuto' },
          ],
        }}
        onSave={onSave}
      />
    );

    const addBtn = screen.getByTestId('add-skill-button');
    for (let i = 0; i < 6; i += 1) {
      fireEvent.click(addBtn);
    }
    expect(addBtn).toBeDisabled();
    expect(screen.getAllByTestId(/^skill-title-/).length).toBe(8);

    // Trim back down to 2 skills and swap order
    const deleteBtns = screen.getAllByRole('button', { name: /Fähigkeit entfernen|Remove skill/i });
    for (let i = 7; i >= 2; i -= 1) {
      fireEvent.click(deleteBtns[i]);
    }
    expect(addBtn).toBeEnabled();

    fireEvent.change(screen.getByTestId('skill-text-0'), { target: { value: '  Neu 1  ' } });
    fireEvent.change(screen.getByTestId('skill-pricing-1'), { target: { value: ' 25 FreeTaler ' } });

    const moveDownBtns = screen.getAllByTitle(/Nach unten|Move down/i);
    fireEvent.click(moveDownBtns[0]);

    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
        skills: [
          expect.objectContaining({ title: 'Zweite Fähigkeit', text: 'Alt 2', pricing: '25 FreeTaler' }),
          expect.objectContaining({ title: 'Erste Fähigkeit', text: 'Neu 1', pricing: '10 Minuto' }),
        ],
      }));
    });
  });

  it('hides contacts-only fields when switching live preview perspective to forwarded in Expert mode', () => {
    render(
      <UiModeProvider initialMode="expert">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={mockMyProfile}
          onSave={vi.fn()}
        />
      </UiModeProvider>
    );

    // Direct contact perspective shows both everyone fields and contacts-only fields
    expect(screen.getByText('max@holz.de')).toBeInTheDocument();
    expect(screen.getByText('+49170123456')).toBeInTheDocument();
    expect(screen.getByText('Waldweg 1')).toBeInTheDocument();

    // Forwarded perspective hides contacts-only fields while preserving everyone fields
    fireEvent.click(screen.getByRole('tab', { name: /Über Ecken|Indirect/i }));
    expect(screen.queryByText('max@holz.de')).not.toBeInTheDocument();
    expect(screen.queryByText('+49170123456')).not.toBeInTheDocument();
    expect(screen.queryByText('Waldweg 1')).not.toBeInTheDocument();
    expect(screen.getByText('Max Mustermann')).toBeInTheDocument();
    expect(screen.getByText('Mustermann Holz')).toBeInTheDocument();
    expect(screen.getByTestId('preview-hidden-fields-summary')).toBeInTheDocument();
  });

  it('surfaces onSave, GPS lookup, and avatar compression errors without closing modal', async () => {
    const geoModule = await import('../../../utils/geoUtils');
    const imgModule = await import('../../../utils/imageCompression');
    vi.mocked(geoModule.getCurrentLocation).mockRejectedValueOnce(new Error('GPS permission denied'));
    vi.mocked(imgModule.compressAvatarToWebpDataUri).mockRejectedValueOnce(new Error('Corrupt image file'));

    const onSave = vi.fn().mockRejectedValueOnce(new Error('Card storage failed'));
    const onClose = vi.fn();

    render(
      <UiModeProvider initialMode="expert">
        <ProfileCardEditor
          isOpen={true}
          onClose={onClose}
          myProfile={mockMyProfile}
          onSave={onSave}
        />
      </UiModeProvider>
    );

    fireEvent.click(screen.getByTestId('fetch-gps-btn'));
    expect(await screen.findByText('GPS permission denied')).toBeInTheDocument();

    const badFile = new File(['x'], 'bad.jpg', { type: 'image/jpeg' });
    fireEvent.change(screen.getByTestId('avatar-file-input'), { target: { files: [badFile] } });
    expect(await screen.findByText('Corrupt image file')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    expect(await screen.findByText('Card storage failed')).toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
  });

  it('requests exact mode for precision >= 3, region mode for precision 2, and drops stale GPS after manual edit', async () => {
    const geoModule = await import('../../../utils/geoUtils');
    const getCurrentLocationMock = vi.mocked(geoModule.getCurrentLocation);
    getCurrentLocationMock.mockClear();

    let resolvePendingGps!: (val: string) => void;
    let pendingSignal: AbortSignal | undefined;
    getCurrentLocationMock.mockImplementationOnce(
      (_decimals, opts) => {
        pendingSignal = opts?.signal;
        return new Promise<string>((resolve) => {
          resolvePendingGps = resolve;
        });
      },
    );

    render(
      <UiModeProvider initialMode="expert">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{
            ...mockMyProfile,
            profile: { ...mockMyProfile.profile, coordinates: undefined },
            visibility: { ...mockMyProfile.visibility, coordinates: 'contacts' },
          }}
          onSave={vi.fn()}
        />
      </UiModeProvider>
    );

    // Default precision 2 requests region mode
    fireEvent.click(screen.getByTestId('fetch-gps-btn'));
    expect(getCurrentLocationMock).toHaveBeenLastCalledWith(
      6,
      expect.objectContaining({ mode: 'region', signal: expect.any(AbortSignal) }),
    );

    // Manual edit aborts pending GPS and late resolution must not overwrite user input
    const coordsInput = screen.getByTestId('profile-coordinates-input') as HTMLInputElement;
    fireEvent.change(coordsInput, { target: { value: '50.1100, 8.6800' } });
    expect(pendingSignal?.aborted).toBe(true);
    resolvePendingGps('48.1371, 11.5761');
    await waitFor(() => {
      expect(coordsInput.value).toBe('50.1100, 8.6800');
    });

    // Precision 4 (~10 m) requests exact mode
    fireEvent.change(screen.getByTestId('coord-precision-select'), { target: { value: '4' } });
    fireEvent.click(screen.getByTestId('fetch-gps-btn'));
    await waitFor(() => {
      expect(getCurrentLocationMock).toHaveBeenLastCalledWith(
        6,
        expect.objectContaining({ mode: 'exact', signal: expect.any(AbortSignal) }),
      );
    });
  });

  it('classifies presets in detectCardPreset, clamps street off everyone on save, and preserves edits across rerender', async () => {
    expect(detectCardPreset({
      name: 'everyone', city: 'everyone', coordinates: 'everyone',
      organization: 'contacts', community: 'contacts', email: 'contacts',
      phone: 'contacts', picture: 'contacts', url: 'contacts',
      street: 'nobody', gender: 'nobody',
    })).toBe('private');
    expect(detectCardPreset({
      name: 'everyone', organization: 'everyone', community: 'everyone',
      city: 'everyone', picture: 'everyone', url: 'everyone', coordinates: 'everyone',
      street: 'nobody', email: 'contacts', phone: 'contacts', gender: 'nobody',
    })).toBe('local');
    expect(detectCardPreset({
      name: 'everyone', organization: 'everyone', community: 'everyone',
      city: 'everyone', picture: 'everyone', url: 'everyone', coordinates: 'everyone',
      street: 'nobody', email: 'everyone', phone: 'everyone', gender: 'nobody',
    })).toBe('business');
    expect(detectCardPreset(mockMyProfile.visibility)).toBe('custom');

    const onSave = vi.fn().mockResolvedValue(undefined);
    const unsafeStreetProfile: FrontendMyMarketProfile = {
      ...mockMyProfile,
      profile: { ...mockMyProfile.profile, coordinates: '52.52, 13.40' },
      visibility: { ...mockMyProfile.visibility, street: 'everyone' as unknown as 'contacts' },
    };

    const { rerender } = render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={unsafeStreetProfile}
        onSave={onSave}
      />
    );

    const firstNameInput = screen.getByPlaceholderText(/Vorname|First Name/i);
    fireEvent.change(firstNameInput, { target: { value: 'Unsaved Name' } });

    rerender(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={{
          ...unsafeStreetProfile,
          profile: { ...unsafeStreetProfile.profile, firstName: 'Background Sync Name' },
        }}
        onSave={onSave}
      />
    );

    expect(screen.getByPlaceholderText(/Vorname|First Name/i)).toHaveValue('Unsaved Name');

    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
        profile: expect.objectContaining({ firstName: 'Unsaved Name' }),
        visibility: expect.objectContaining({ street: 'contacts' }),
      }));
    });
  });

  it('rejects publishing an empty card with no visible fields, skills, or active ads', () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    const emptyProfile: FrontendMyMarketProfile = {
      profile: {
        id: 'did:key:z6MkEmpty',
        firstName: '',
        lastName: '',
      },
      visibility: {
        name: 'everyone',
        organization: 'everyone',
        community: 'everyone',
        city: 'everyone',
        street: 'contacts',
        email: 'contacts',
        phone: 'contacts',
        coordinates: 'everyone',
        gender: 'nobody',
        url: 'everyone',
        picture: 'everyone',
      },
      skills: [],
      maxHops: 2,
      validityYears: 2,
      allowInquiries: true,
      published: false,
      qrIsPartial: false,
      ads: [],
    };

    render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={emptyProfile}
        onSave={onSave}
      />
    );

    const publishSwitch = screen.getByTestId('editor-publish-checkbox');
    fireEvent.click(publishSwitch);
    fireEvent.click(screen.getByTestId('save-profile-card-button'));

    expect(onSave).not.toHaveBeenCalled();
    expect(
      screen.getByText(/sichtbares Profilfeld|visible profile field|mindestens einen/i)
    ).toBeInTheDocument();
  });

  it('masks raw circle coordinates in Simple mode, exposes them in Expert mode, and syncs marketplace coordinates only from the jittered center without silent geocoding on save', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    vi.mocked(geocodeAddress).mockClear();

    // 1. Simple Mode hides raw coordinates behind readable offline city label and enforces visibility on preview
    const { unmount: unmountSimple } = render(
      <UiModeProvider initialMode="simple">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{
            ...mockMyProfile,
            visibility: {
              ...mockMyProfile.visibility,
              coordinates: 'everyone',
            },
            profile: {
              ...mockMyProfile.profile,
              coordinates: '52.52, 13.40',
              geo: ['52.52:13.4:5'],
            },
          }}
          onSave={onSave}
        />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('profile-geo-summary')).toHaveTextContent(/Berlin/i);
    expect(screen.getByTestId('profile-geo-summary')).not.toHaveTextContent('52.52:13.4:5');
    expect(screen.getByTestId('profile-preview-geo')).toHaveTextContent(/Berlin/i);
    fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
    expect(screen.getByTestId('profile-geo-chips')).toHaveTextContent(/Berlin/i);
    expect(screen.getByTestId('profile-geo-chips')).not.toHaveTextContent('52.52:13.4:5');
    unmountSimple();

    // 1b. Preview hides approximate location when coordinates visibility is 'nobody' or 'contacts'-only in forwarded view
    const { unmount: unmountVis } = render(
      <UiModeProvider initialMode="expert">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{
            ...mockMyProfile,
            visibility: {
              ...mockMyProfile.visibility,
              coordinates: 'contacts',
            },
            profile: {
              ...mockMyProfile.profile,
              coordinates: '52.52, 13.40',
              geo: ['52.52:13.4:5'],
            },
          }}
          onSave={onSave}
        />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('profile-preview-geo')).toHaveTextContent(/Berlin/i);
    // Switch preview perspective to forwarded -> contacts-only coordinates must disappear
    fireEvent.click(screen.getByRole('tab', { name: /Über Ecken|Indirect/i }));
    expect(screen.queryByTestId('profile-preview-geo')).not.toBeInTheDocument();
    // Switch back to direct contact and cycle coordinates visibility from contacts -> nobody -> must also hide
    fireEvent.click(screen.getByRole('tab', { name: /^Direkt\b|^Direct\b/i }));
    expect(screen.getByTestId('profile-preview-geo')).toHaveTextContent(/Berlin/i);
    fireEvent.click(screen.getByTestId('visibility-btn-coordinates'));
    expect(screen.queryByTestId('profile-preview-geo')).not.toBeInTheDocument();
    unmountVis();

    // 2. Selecting a region in offline search populates empty coordinates from the jittered circle center without calling geocodeAddress
    const { unmount: unmountAdd } = render(
      <UiModeProvider initialMode="simple">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{
            ...mockMyProfile,
            profile: {
              ...mockMyProfile.profile,
              coordinates: undefined,
              geo: [],
              address: { city: '', zipCode: '', country: '' },
            },
          }}
          onSave={onSave}
        />
      </UiModeProvider>,
    );

    // Country field is editable independently
    fireEvent.change(screen.getByTestId('profile-country-input'), { target: { value: 'DE' } });
    fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Erfurt' } });
    fireEvent.click(await screen.findByTestId('geo-offline-city-Erfurt'));
    expect(screen.getByTestId('offline-geo-map-preview')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledTimes(1);
    });
    const savedProfile = onSave.mock.calls[0][0].profile;
    expect(savedProfile.geo).toHaveLength(1);
    const [latStr, lonStr, radiusStr] = savedProfile.geo[0].split(':');
    expect(radiusStr).toBe('5');
    expect(savedProfile.coordinates).toBe(`${Number(latStr).toFixed(2)}, ${Number(lonStr).toFixed(2)}`);
    expect(savedProfile.address?.country).toBe('DE');
    expect(geocodeAddress).not.toHaveBeenCalled();
    unmountAdd();
    onSave.mockClear();

    // 3. Expert Mode exposes raw geo string, updates auto-synced coordinates on reroll, and clears auto-synced coordinates when geo is removed
    const { unmount: unmountAutoSync } = render(
      <UiModeProvider initialMode="expert">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{
            ...mockMyProfile,
            profile: {
              ...mockMyProfile.profile,
              coordinates: '52.52, 13.40',
              geo: ['52.52:13.4:5'],
            },
          }}
          onSave={onSave}
        />
      </UiModeProvider>,
    );

    fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
    expect(screen.getByTestId('profile-geo-chips')).toHaveTextContent('52.52:13.4:5');

    fireEvent.click(screen.getByTestId('geo-tier-0-80'));
    expect(screen.getByTestId('profile-geo-chips')).toHaveTextContent('52.52:13.4:80');

    fireEvent.click(screen.getByTestId('geo-remove-0'));
    expect(screen.queryByTestId('profile-geo-chips')).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(
        expect.objectContaining({
          profile: expect.objectContaining({
            coordinates: undefined,
            geo: [],
          }),
        }),
      );
    });
    unmountAutoSync();
    onSave.mockClear();

    // 4. Reroll after picking an offline city keeps marketplace coordinates in sync (never leaks two jitter samples)
    let rollSeq = 0;
    const randomSpy = vi
      .spyOn(globalThis.crypto, 'getRandomValues')
      .mockImplementation(<T extends ArrayBufferView | null>(arr: T): T => {
        if (arr instanceof Uint32Array) {
          rollSeq += 1;
          arr[0] = rollSeq === 1 ? 0x1000_0000 : 0xe000_0000;
          arr[1] = rollSeq === 1 ? 0x2000_0000 : 0x9000_0000;
        }
        return arr;
      });
    try {
      const { unmount: unmountReroll } = render(
        <UiModeProvider initialMode="simple">
          <ProfileCardEditor
            isOpen={true}
            onClose={vi.fn()}
            myProfile={{
              ...mockMyProfile,
              profile: {
                ...mockMyProfile.profile,
                coordinates: undefined,
                geo: [],
              },
            }}
            onSave={onSave}
          />
        </UiModeProvider>,
      );

      fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Erfurt' } });
      fireEvent.click(await screen.findByTestId('geo-offline-city-Erfurt'));
      fireEvent.click(screen.getByTestId('geo-reroll-0'));
      fireEvent.click(screen.getByTestId('save-profile-card-button'));

      await waitFor(() => expect(onSave).toHaveBeenCalledTimes(1));
      const rerolledSaved = onSave.mock.calls[0][0].profile;
      const [rLat, rLon] = rerolledSaved.geo[0].split(':');
      expect(rerolledSaved.coordinates).toBe(`${Number(rLat).toFixed(2)}, ${Number(rLon).toFixed(2)}`);
      unmountReroll();
    } finally {
      randomSpy.mockRestore();
    }
    onSave.mockClear();

    // 5. Manually chosen coordinates are preserved when geo is removed
    render(
      <UiModeProvider initialMode="expert">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{
            ...mockMyProfile,
            profile: {
              ...mockMyProfile.profile,
              coordinates: '48.14, 11.58',
              geo: ['52.52:13.4:5'],
            },
          }}
          onSave={onSave}
        />
      </UiModeProvider>,
    );
    fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
    fireEvent.click(screen.getByTestId('geo-remove-0'));
    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(
        expect.objectContaining({
          profile: expect.objectContaining({
            coordinates: '48.14, 11.58',
            geo: [],
          }),
        }),
      );
    });
  });

  it('does not trigger silent Nominatim geocoding on save when address changes or is cleared', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    vi.mocked(geocodeAddress).mockClear();

    render(
      <UiModeProvider initialMode="simple">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{
            ...mockMyProfile,
            profile: {
              ...mockMyProfile.profile,
              coordinates: undefined,
              geo: ['51.11:10.93:5'],
              address: { zipCode: '99189', city: 'Gebesee', country: 'DE' },
            },
          }}
          onSave={onSave}
        />
      </UiModeProvider>,
    );

    fireEvent.change(screen.getByPlaceholderText(/Ort|City/i), { target: { value: 'München' } });
    fireEvent.click(screen.getByTestId('save-profile-card-button'));

    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(
        expect.objectContaining({
          profile: expect.objectContaining({
            geo: ['51.11:10.93:5'],
            coordinates: '51.11, 10.93',
          }),
        }),
      );
    });
    expect(geocodeAddress).not.toHaveBeenCalled();
  });

  it('prevents double-submit while an in-flight save is pending', async () => {
    let resolveSave: (() => void) | undefined;
    const onSave = vi.fn().mockImplementation(
      () => new Promise<void>((resolve) => { resolveSave = resolve; }),
    );

    render(
      <UiModeProvider initialMode="simple">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={mockMyProfile}
          onSave={onSave}
        />
      </UiModeProvider>,
    );

    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    fireEvent.submit(document.getElementById('profile-card-editor-form')!);
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledTimes(1);
    });
    resolveSave?.();
  });

  it('uses an ISO 5218 select for profile gender and normalizes legacy free-text values to undefined', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    const legacyProfile: FrontendMyMarketProfile = {
      ...mockMyProfile,
      profile: {
        ...mockMyProfile.profile,
        gender: 'weiblich',
      },
    };

    const { rerender } = render(
      <UiModeProvider initialMode="simple">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={legacyProfile}
          onSave={onSave}
        />
      </UiModeProvider>,
    );

    const genderSelect = screen.getByTestId('profile-gender-select') as HTMLSelectElement;
    expect(Array.from(genderSelect.options).map((o) => o.value)).toEqual(['', '1', '2', '9']);
    expect(genderSelect.value).toBe('');

    // Saving without changing gender strips stale free-text instead of re-sending "weiblich"
    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledTimes(1);
    });
    expect(onSave.mock.calls[0][0].profile.gender).toBeUndefined();

    // Selecting ISO 5218 "2" saves "2"
    onSave.mockClear();
    rerender(
      <UiModeProvider initialMode="simple">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={mockMyProfile}
          onSave={onSave}
        />
      </UiModeProvider>,
    );
    fireEvent.change(screen.getByTestId('profile-gender-select'), { target: { value: '2' } });
    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(
        expect.objectContaining({
          profile: expect.objectContaining({ gender: '2' }),
        }),
      );
    });
  });

  it('does not render allow-inquiries checkbox and preserves allowInquiries unchanged on save', async () => {
    for (const initialAllow of [true, false]) {
      const onSave = vi.fn().mockResolvedValue(undefined);
      const { unmount } = render(
        <UiModeProvider initialMode="simple">
          <ProfileCardEditor
            isOpen={true}
            onClose={vi.fn()}
            myProfile={{ ...mockMyProfile, allowInquiries: initialAllow }}
            onSave={onSave}
          />
        </UiModeProvider>,
      );

      expect(screen.queryByTestId('profile-allow-inquiries-checkbox')).not.toBeInTheDocument();
      fireEvent.click(screen.getByTestId('save-profile-card-button'));
      await waitFor(() => {
        expect(onSave).toHaveBeenCalledWith(
          expect.objectContaining({ allowInquiries: initialAllow }),
        );
      });
      unmount();
    }
  });

  it('hides sharing options when unpublished and shows honest unpublish + active-ads notice on published->unpublished toggle', () => {
    const { unmount } = render(
      <UiModeProvider initialMode="simple">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{ ...mockMyProfile, published: false, ads: [] }}
          onSave={vi.fn()}
        />
      </UiModeProvider>,
    );

    expect(screen.queryByTestId('card-sharing-options-panel')).not.toBeInTheDocument();
    expect(screen.queryByTestId('toggle-sharing-options-btn')).not.toBeInTheDocument();
    expect(screen.getByTestId('preview-local-only-banner')).toBeInTheDocument();
    expect(screen.queryByRole('tab', { name: /Über Ecken|Indirect/i })).not.toBeInTheDocument();
    expect(screen.queryByTestId('field-badge-email')).not.toBeInTheDocument();
    expect(screen.queryByTestId('unpublish-honest-notice')).not.toBeInTheDocument();
    unmount();

    render(
      <UiModeProvider initialMode="simple">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{
            ...mockMyProfile,
            published: true,
            ads: [
              {
                id: 'ad-1',
                kind: 'offer',
                title: 'Stuhlreparatur',
                publishedAt: 1700000000,
                expiresAt: 1800000000,
                allowInquiries: true,
                status: 'active',
                daysLeft: 30,
                published: true,
              },
            ],
          }}
          onSave={vi.fn()}
        />
      </UiModeProvider>,
    );

    fireEvent.click(screen.getByTestId('editor-publish-checkbox'));
    expect(screen.getByTestId('unpublish-honest-notice')).toBeInTheDocument();
    expect(screen.getByTestId('unpublish-active-ads-warning')).toHaveTextContent(/1/);
  });

  it('auto-expands on publish off->on, hides over-hops row & preview switcher on hop 1, shows both on hop 2/3 in Simple mode, and saves edited maxHops', async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(
      <UiModeProvider initialMode="simple">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{ ...mockMyProfile, published: false, maxHops: 2 }}
          onSave={onSave}
        />
      </UiModeProvider>,
    );

    // Off -> On auto-expands the sharing options panel
    fireEvent.click(screen.getByTestId('editor-publish-checkbox'));
    expect(screen.getByTestId('card-sharing-options-panel')).toBeInTheDocument();
    expect(screen.getByTestId('over-hops-visibility-row')).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: /Über Ecken|Indirect/i })).toBeInTheDocument();

    // Selecting a preset switches preview to Indirect (Über Ecken) live
    fireEvent.click(screen.getByTestId('preset-option-local'));
    expect(screen.getByRole('tab', { name: /Über Ecken|Indirect/i })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('preview-hidden-fields-summary')).toBeInTheDocument();

    // Switching to hop 1 (Direct) hides over-hops row & preview switcher
    fireEvent.click(screen.getByTestId('preset-option-near'));
    expect(screen.queryByTestId('over-hops-visibility-row')).not.toBeInTheDocument();
    expect(screen.queryByRole('tab', { name: /Über Ecken|Indirect/i })).not.toBeInTheDocument();

    // Switch to hop 3 (Far) and save -> persists maxHops: 3
    fireEvent.click(screen.getByTestId('preset-option-far'));
    expect(screen.getByTestId('over-hops-visibility-row')).toBeInTheDocument();

    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith(expect.objectContaining({ maxHops: 3, published: true }));
    });
  });

  it('restores saved GPS precision on reopen and preserves raw digits across 4->2->4 toggles before save', () => {
    const { unmount } = render(
      <UiModeProvider initialMode="expert">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{
            ...mockMyProfile,
            profile: { ...mockMyProfile.profile, coordinates: '48.1351, 11.5820' },
            visibility: { ...mockMyProfile.visibility, coordinates: 'contacts' },
          }}
          onSave={vi.fn()}
        />
      </UiModeProvider>,
    );

    const precisionSelect = screen.getByTestId('coord-precision-select') as HTMLSelectElement;
    expect(precisionSelect.value).toBe('4');

    // Toggling 4 -> 2 -> 4 preserves original unrounded digits in editor session
    fireEvent.change(precisionSelect, { target: { value: '2' } });
    expect(screen.getByDisplayValue('48.14, 11.58')).toBeInTheDocument();
    fireEvent.change(precisionSelect, { target: { value: '4' } });
    expect(screen.getByDisplayValue('48.1351, 11.5820')).toBeInTheDocument();
    unmount();

    // Also restores precision 3 when coordinates are stored with visibility 'nobody'
    render(
      <UiModeProvider initialMode="expert">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{
            ...mockMyProfile,
            profile: { ...mockMyProfile.profile, coordinates: '48.100, 11.580' },
            visibility: { ...mockMyProfile.visibility, coordinates: 'nobody' },
          }}
          onSave={vi.fn()}
        />
      </UiModeProvider>,
    );
    expect((screen.getByTestId('coord-precision-select') as HTMLSelectElement).value).toBe('3');
  });

  it('opens sharing options panel expanded immediately when initialExpandSharing is true on a published card', () => {
    const { unmount } = render(
      <UiModeProvider initialMode="simple">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{ ...mockMyProfile, published: true }}
          initialExpandSharing={true}
          onSave={vi.fn()}
        />
      </UiModeProvider>,
    );
    expect(screen.getByTestId('card-sharing-options-panel')).toBeInTheDocument();
    expect(screen.getByTestId('toggle-sharing-options-btn')).toHaveAttribute('aria-expanded', 'true');
    unmount();

    render(
      <UiModeProvider initialMode="simple">
        <ProfileCardEditor
          isOpen={true}
          onClose={vi.fn()}
          myProfile={{ ...mockMyProfile, published: true }}
          onSave={vi.fn()}
        />
      </UiModeProvider>,
    );
    expect(screen.queryByTestId('card-sharing-options-panel')).not.toBeInTheDocument();
    expect(screen.getByTestId('toggle-sharing-options-btn')).toHaveAttribute('aria-expanded', 'false');
  });

  it('triggers avatar file input when clicking the circular avatar preview and renders geo region before optional fields', () => {
    render(
      <ProfileCardEditor
        isOpen={true}
        onClose={vi.fn()}
        myProfile={mockMyProfile}
        onSave={vi.fn()}
      />,
    );

    const fileInput = screen.getByTestId('avatar-file-input');
    const clickSpy = vi.spyOn(fileInput, 'click');
    try {
      fireEvent.click(screen.getByTestId('avatar-upload-trigger'));
      expect(clickSpy).toHaveBeenCalledTimes(1);
    } finally {
      clickSpy.mockRestore();
    }

    const geoSection = screen.getByTestId('profile-geo-section');
    const orgInput = screen.getByDisplayValue('Mustermann Holz');
    const communityInput = screen.getByDisplayValue('Zimmerer e.V.');
    const genderSelect = screen.getByTestId('profile-gender-select');

    // Geo region MUST precede optional fields in document order
    expect(geoSection.compareDocumentPosition(orgInput) & Node.DOCUMENT_POSITION_FOLLOWING).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    expect(geoSection.compareDocumentPosition(communityInput) & Node.DOCUMENT_POSITION_FOLLOWING).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    expect(geoSection.compareDocumentPosition(genderSelect) & Node.DOCUMENT_POSITION_FOLLOWING).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });

  it('blocks Save when unconfirmed text remains in GeoRegionEditor (even collapsed), allows Cancel immediately without writing search origin, and seeds search origin once after Save', async () => {
    localStorage.clear();
    const { loadMarketSearchOrigin, saveMarketSearchOrigin } = await import('../../../utils/marketSearchOrigin');
    const onSave = vi.fn().mockResolvedValue(undefined);
    const onClose = vi.fn();

    const { rerender } = render(
      <ProfileCardEditor
        isOpen={true}
        onClose={onClose}
        myProfile={{
          ...mockMyProfile,
          profile: { ...mockMyProfile.profile, id: 'did:key:alice-geo-seed', geo: [] },
        }}
        onSave={onSave}
      />,
    );

    // Type PLZ without applying it, collapse section, switch to mobile Preview tab, and click Save
    fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: '50667' } });
    fireEvent.click(screen.getByTestId('geo-region-disclosure-toggle'));
    fireEvent.click(screen.getByTestId('mobile-preview-toggle'));
    expect(screen.getByTestId('mobile-preview-toggle')).toHaveAttribute('aria-pressed', 'true');
    fireEvent.click(screen.getByTestId('save-profile-card-button'));

    expect(onSave).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    // Switches back to Edit tab, re-expands section, focuses input, and shows clear inline error
    expect(await screen.findByTestId('geo-pending-save-error')).toBeInTheDocument();
    expect(screen.getByTestId('mobile-editor-tab')).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByTestId('geo-place-search-input')).toHaveValue('50667');
    expect(screen.getByTestId('geo-place-search-input')).toHaveFocus();

    // Cancel closes immediately without persisting anything
    fireEvent.click(screen.getByRole('button', { name: /abbrechen|cancel/i }));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(loadMarketSearchOrigin('did:key:alice-geo-seed')).toBeNull();

    // Re-open, select Erfurt, cancel first -> MUST NOT write marketSearchOrigin
    onClose.mockClear();
    rerender(
      <ProfileCardEditor
        isOpen={false}
        onClose={onClose}
        myProfile={{
          ...mockMyProfile,
          profile: { ...mockMyProfile.profile, id: 'did:key:alice-geo-seed', geo: [] },
        }}
        onSave={onSave}
      />,
    );
    rerender(
      <ProfileCardEditor
        isOpen={true}
        onClose={onClose}
        myProfile={{
          ...mockMyProfile,
          profile: { ...mockMyProfile.profile, id: 'did:key:alice-geo-seed', geo: [] },
        }}
        onSave={onSave}
      />,
    );

    fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Erfurt' } });
    fireEvent.click(screen.getByTestId('geo-offline-city-Erfurt'));
    fireEvent.click(screen.getByRole('button', { name: /abbrechen|cancel/i }));
    expect(loadMarketSearchOrigin('did:key:alice-geo-seed')).toBeNull();

    // Re-open, select Erfurt, and Save -> seeds local search origin with rounded anchor and source 'card'
    rerender(
      <ProfileCardEditor
        isOpen={false}
        onClose={onClose}
        myProfile={{
          ...mockMyProfile,
          profile: { ...mockMyProfile.profile, id: 'did:key:alice-geo-seed', geo: [] },
        }}
        onSave={onSave}
      />,
    );
    rerender(
      <ProfileCardEditor
        isOpen={true}
        onClose={onClose}
        myProfile={{
          ...mockMyProfile,
          profile: { ...mockMyProfile.profile, id: 'did:key:alice-geo-seed', geo: [] },
        }}
        onSave={onSave}
      />,
    );
    fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Erfurt' } });
    fireEvent.click(screen.getByTestId('geo-offline-city-Erfurt'));
    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledTimes(1);
    });
    const seeded = loadMarketSearchOrigin('did:key:alice-geo-seed');
    expect(seeded).toEqual({
      lat: 50.98,
      lon: 11.04,
      label: 'Erfurt, DE',
      source: 'card',
    });
    // Saved public profile.geo MUST remain canonical 2-decimal circle (never raw 3-decimal anchor)
    const savedGeo = onSave.mock.calls[0][0].profile.geo as string[];
    expect(savedGeo).toHaveLength(1);
    expect(savedGeo[0]).toMatch(/^-?\d+(\.\d{1,2})?:-?\d+(\.\d{1,2})?:5$/);

    // Existing manual/gps search origin must NEVER be overwritten on subsequent profile save
    saveMarketSearchOrigin('did:key:alice-geo-seed', {
      lat: 48.137,
      lon: 11.576,
      label: 'München',
      source: 'gps',
    });
    onSave.mockClear();
    rerender(
      <ProfileCardEditor
        isOpen={false}
        onClose={onClose}
        myProfile={{
          ...mockMyProfile,
          profile: { ...mockMyProfile.profile, id: 'did:key:alice-geo-seed', geo: [] },
        }}
        onSave={onSave}
      />,
    );
    rerender(
      <ProfileCardEditor
        isOpen={true}
        onClose={onClose}
        myProfile={{
          ...mockMyProfile,
          profile: { ...mockMyProfile.profile, id: 'did:key:alice-geo-seed', geo: [] },
        }}
        onSave={onSave}
      />,
    );
    fireEvent.change(screen.getByTestId('geo-place-search-input'), { target: { value: 'Berlin' } });
    fireEvent.click(screen.getByTestId('geo-offline-city-Berlin'));
    fireEvent.click(screen.getByTestId('save-profile-card-button'));
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledTimes(1);
    });
    expect(loadMarketSearchOrigin('did:key:alice-geo-seed')).toEqual({
      lat: 48.137,
      lon: 11.576,
      label: 'München',
      source: 'gps',
    });
    localStorage.clear();
  });
});
