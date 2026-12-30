// src/components/marketplace/ProfileCardEditor.tsx
import React, { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Edit3, Eye, User } from 'lucide-react';
import {
    FrontendMyMarketProfile,
    FrontendSaveMyMarketProfileRequest,
} from '../../types';
import { ModalShell } from '../ui/ModalShell';
import { Disclosure } from '../ui/Disclosure';
import { Button } from '../ui/Button';
import {
    CARD_VISIBILITY_PRESETS,
    CardPresetId,
    detectCardPreset,
    useProfileCardEditor,
} from './useProfileCardEditor';
import { GeoRegionEditor } from '../geo/GeoRegionEditor';
import { ProfileCardVisibilitySection } from './ProfileCardVisibilitySection';
import { ProfileCardMediaSection } from './ProfileCardMediaSection';
import { ProfileCardContactSection } from './ProfileCardContactSection';
import { ProfileCardBioSkillsSection } from './ProfileCardBioSkillsSection';
import { ProfileCardPreview } from './ProfileCardPreview';

export type { CardPresetId };
export { CARD_VISIBILITY_PRESETS, detectCardPreset };

export interface ProfileCardEditorProps {
    isOpen: boolean;
    onClose: () => void;
    myProfile: FrontendMyMarketProfile;
    onSave: (req: FrontendSaveMyMarketProfileRequest) => Promise<void>;
    initialExpandSharing?: boolean;
}

export const ProfileCardEditor: React.FC<ProfileCardEditorProps> = ({
    isOpen,
    onClose,
    myProfile,
    onSave,
    initialExpandSharing = false,
}) => {
    const { t } = useTranslation();
    const [showMobilePreview, setShowMobilePreview] = useState(false);
    useEffect(() => {
        if (!isOpen) {
            setShowMobilePreview(false);
        }
    }, [isOpen]);
    const {
        profile,
        setProfile,
        visibility,
        skills,
        published,
        setPublished,
        wasOriginallyPublished,
        maxHops,
        setMaxHops,
        validityYears,
        setValidityYears,
        previewPerspective,
        setPreviewPerspective,
        isSaving,
        error,
        coordPrecision,
        coordNotice,
        isLocating,
        geoError,
        geoPendingError,
        geoExpandSignal,
        geoFocusSignal,
        applyPreset,
        cycleVisibility,
        handlePrecisionChange,
        handleGeoChange,
        handlePendingGeoSearchChange,
        handlePrimaryOriginAnchorChange,
        handleCoordinatesChange,
        handleFetchGps,
        handleGeocodeAddress,
        handleHideCityAndZip,
        handleAvatarFile,
        handleAddSkill,
        handleRemoveSkill,
        handleMoveSkill,
        handleSkillChange,
        handleSubmit,
    } = useProfileCardEditor({ isOpen, myProfile, onSave, onClose });

    useEffect(() => {
        if (geoExpandSignal > 0) {
            setShowMobilePreview(false);
        }
    }, [geoExpandSignal]);

    const activePublishedAdsCount = (myProfile.ads || []).filter(
        (a) => a.published && a.status === 'active',
    ).length;

    const handleApplyPresetWithPreview = (presetId: CardPresetId) => {
        applyPreset(presetId);
        if (maxHops >= 2) {
            setPreviewPerspective('forwarded');
        }
    };

    const handleMaxHopsChangeWithPreview = (hops: 1 | 2 | 3) => {
        setMaxHops(hops);
        if (hops === 1 && previewPerspective === 'forwarded') {
            setPreviewPerspective('contact');
        }
    };

    return (
        <ModalShell
            isOpen={isOpen}
            onClose={onClose}
            maxWidth="5xl"
            bodyClassName="px-3 sm:px-5 py-3"
            title={
                <div className="flex items-center gap-2.5">
                    <div className="w-9 h-9 rounded-xl bg-theme-primary/10 text-theme-primary flex items-center justify-center">
                        <User size={18} />
                    </div>
                    <div>
                        <h2 className="text-base font-bold text-theme-secondary">
                            {t('marketplace.profileCardEditorTitle', 'Mein Profil & Visitenkarte')}
                        </h2>
                        <p className="text-xs text-theme-light">
                            {t('marketplace.profileCardEditorSubtitle', 'Gemeinsamer Editor für dein Profil und deine Visitenkarte')}
                        </p>
                    </div>
                </div>
            }
            footer={
                <div className="flex flex-wrap items-center justify-end gap-3">
                    <Button variant="secondary" type="button" onClick={onClose} disabled={isSaving}>
                        {t('common.cancel', 'Abbrechen')}
                    </Button>
                    <Button
                        variant="primary"
                        type="button"
                        onClick={() => void handleSubmit()}
                        data-testid="save-profile-card-button"
                        disabled={isSaving}
                    >
                        {isSaving ? t('common.saving', 'Speichern...') : t('common.save', 'Speichern')}
                    </Button>
                </div>
            }
        >
            <form id="profile-card-editor-form" onSubmit={handleSubmit} className="space-y-6 pt-2">
                {error && (
                    <div className="text-xs p-3 rounded-xl bg-rose-50 text-rose-800 border border-rose-200">
                        {error}
                    </div>
                )}

                <ProfileCardVisibilitySection
                    published={published}
                    wasOriginallyPublished={wasOriginallyPublished}
                    activePublishedAdsCount={activePublishedAdsCount}
                    maxHops={maxHops}
                    validityYears={validityYears}
                    visibility={visibility}
                    initialExpandSharing={initialExpandSharing}
                    onPublishedChange={setPublished}
                    onMaxHopsChange={handleMaxHopsChangeWithPreview}
                    onValidityYearsChange={setValidityYears}
                    onApplyPreset={handleApplyPresetWithPreview}
                />

                <div className="flex lg:hidden bg-bg-card-alternate p-1.5 rounded-2xl border border-theme-light-border/40 gap-1.5 shadow-inner-soft">
                    <button
                        type="button"
                        data-testid="mobile-editor-tab"
                        aria-pressed={!showMobilePreview}
                        onClick={() => setShowMobilePreview(false)}
                        className={`flex-1 inline-flex items-center justify-center gap-1.5 py-2.5 px-3 rounded-xl border text-xs font-bold transition-all cursor-pointer ${
                            !showMobilePreview
                                ? 'bg-theme-primary text-white border-theme-primary shadow-sm'
                                : 'bg-white text-theme-secondary border-theme-light-border/40 hover:border-theme-primary/50 hover:text-theme-primary'
                        }`}
                    >
                        <Edit3 size={14} className="shrink-0" />
                        <span>{t('marketplace.editCardBtn', 'Bearbeiten')}</span>
                    </button>
                    <button
                        type="button"
                        data-testid="mobile-preview-toggle"
                        aria-pressed={showMobilePreview}
                        onClick={() => setShowMobilePreview(true)}
                        className={`flex-1 inline-flex items-center justify-center gap-1.5 py-2.5 px-3 rounded-xl border text-xs font-bold transition-all cursor-pointer ${
                            showMobilePreview
                                ? 'bg-theme-primary text-white border-theme-primary shadow-sm'
                                : 'bg-white text-theme-secondary border-theme-light-border/40 hover:border-theme-primary/50 hover:text-theme-primary'
                        }`}
                    >
                        <Eye size={14} className="shrink-0" />
                        <span>{t('marketplace.mobilePreviewTab', 'Vorschau')}</span>
                    </button>
                </div>

                <div className="grid grid-cols-1 lg:grid-cols-12 gap-5 lg:gap-6 items-start">
                    <div className={`${showMobilePreview ? 'hidden lg:block' : 'block'} lg:col-span-7 space-y-6`}>
                        <ProfileCardMediaSection
                            profile={profile}
                            visibility={visibility}
                            published={published}
                            maxHops={maxHops}
                            onProfileChange={setProfile}
                            onCycleVisibility={cycleVisibility}
                            onAvatarFile={handleAvatarFile}
                            geoSlot={
                                <div className="space-y-2 pt-1">
                                    <GeoRegionEditor
                                        geo={profile.geo || []}
                                        onChange={handleGeoChange}
                                        addressForShortcut={profile.address}
                                        onPendingSearchChange={handlePendingGeoSearchChange}
                                        onPrimaryOriginAnchorChange={handlePrimaryOriginAnchorChange}
                                        expandSignal={geoExpandSignal}
                                        focusSignal={geoFocusSignal}
                                        pendingError={geoPendingError}
                                    />
                                    <p className="text-[11px] text-theme-light leading-snug">
                                        {t(
                                            'marketplace.geoCardPrimaryRegionHint',
                                            'Wird automatisch als Startwert für deine Marktplatz-Suche genutzt.',
                                        )}
                                    </p>
                                </div>
                            }
                        />

                        <ProfileCardContactSection
                            profile={profile}
                            visibility={visibility}
                            published={published}
                            maxHops={maxHops}
                            coordPrecision={coordPrecision}
                            coordNotice={coordNotice}
                            isLocating={isLocating}
                            geoError={geoError}
                            onProfileChange={setProfile}
                            onCycleVisibility={cycleVisibility}
                            onPrecisionChange={handlePrecisionChange}
                            onCoordinatesChange={handleCoordinatesChange}
                            onFetchGps={handleFetchGps}
                            onGeocodeAddress={handleGeocodeAddress}
                            onHideCityAndZip={handleHideCityAndZip}
                        />

                        <Disclosure
                            title={t('marketplace.sectionSkills', 'Fähigkeiten & Angebote')}
                            badge={skills.length > 0 ? String(skills.length) : undefined}
                            defaultOpen={skills.length > 0}
                            toggleTestId="profile-skills-disclosure-toggle"
                            className="border border-theme-subtle rounded-2xl bg-white/50 overflow-hidden"
                            buttonClassName="px-4 py-3 text-xs font-black uppercase tracking-wider text-theme-secondary"
                            contentClassName="px-4 pb-4"
                        >
                            <ProfileCardBioSkillsSection
                                skills={skills}
                                onAddSkill={handleAddSkill}
                                onRemoveSkill={handleRemoveSkill}
                                onMoveSkill={handleMoveSkill}
                                onSkillChange={handleSkillChange}
                            />
                        </Disclosure>
                    </div>

                    <div className={`${showMobilePreview ? 'block' : 'hidden lg:block'} lg:col-span-5 lg:sticky lg:top-2 lg:self-start`}>
                        <ProfileCardPreview
                            profile={profile}
                            visibility={visibility}
                            skills={skills}
                            published={published}
                            maxHops={maxHops}
                            previewPerspective={previewPerspective}
                            onPerspectiveChange={setPreviewPerspective}
                        />
                    </div>
                </div>
            </form>
        </ModalShell>
    );
};
