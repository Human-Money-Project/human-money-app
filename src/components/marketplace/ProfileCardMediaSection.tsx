// src/components/marketplace/ProfileCardMediaSection.tsx
import React, { useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { Camera, Upload, User } from 'lucide-react';
import { CardFieldVisibility, FrontendUserProfile } from '../../types';
import { normalizeProfileGender } from '../../utils/gender';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { isSafeAvatarDataUri } from '../ui/UserAvatar';
import { FieldVisibilityIndicator } from './ProfileCardVisibilitySection';
import type { ReachHops } from '../settings/ReachChainSelector';

export interface ProfileCardMediaSectionProps {
    profile: FrontendUserProfile;
    visibility: CardFieldVisibility;
    published: boolean;
    maxHops: ReachHops;
    onProfileChange: React.Dispatch<React.SetStateAction<FrontendUserProfile>>;
    onCycleVisibility: (key: keyof CardFieldVisibility) => void;
    onAvatarFile: (file: File) => Promise<void>;
    geoSlot?: React.ReactNode;
}

/**
 * Identity details (Name, Avatar, optional Geo region slot, and optional fields)
 * for the profile card editor.
 */
export const ProfileCardMediaSection: React.FC<ProfileCardMediaSectionProps> = ({
    profile,
    visibility,
    published,
    maxHops,
    onProfileChange,
    onCycleVisibility,
    onAvatarFile,
    geoSlot,
}) => {
    const { t } = useTranslation();
    const avatarInputRef = useRef<HTMLInputElement | null>(null);
    const safeAvatarUri = isSafeAvatarDataUri(profile.pictureUrl) ? profile.pictureUrl.trim() : undefined;

    const handleAvatarFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
        const file = e.target.files?.[0];
        if (!file) return;
        try {
            await onAvatarFile(file);
        } finally {
            e.target.value = '';
        }
    };

    return (
        <div className="space-y-4">
            <div className="flex items-center justify-between border-b border-theme-subtle pb-2">
                <h3 className="text-xs font-black uppercase tracking-wider text-theme-secondary flex items-center gap-2">
                    <User size={14} className="text-theme-primary" />
                    <span>{t('marketplace.sectionAboutMe', 'Über mich')}</span>
                </h3>
            </div>

            <div className="space-y-1.5">
                <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                    <label className="text-[11px] font-bold text-theme-secondary">
                        {t('profile.name', 'Name')}
                    </label>
                    <FieldVisibilityIndicator field="name" visibility={visibility} published={published} maxHops={maxHops} onCycle={onCycleVisibility} />
                </div>
                <div className="grid grid-cols-2 gap-2">
                    <Input
                        placeholder={t('profile.firstName', 'Vorname')}
                        value={profile.firstName || ''}
                        maxLength={80}
                        onChange={(e) => onProfileChange({ ...profile, firstName: e.target.value })}
                    />
                    <Input
                        placeholder={t('profile.lastName', 'Nachname')}
                        value={profile.lastName || ''}
                        maxLength={80}
                        onChange={(e) => onProfileChange({ ...profile, lastName: e.target.value })}
                    />
                </div>
            </div>

            <div className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                    <label className="text-[11px] font-bold text-theme-secondary">
                        {t('marketplace.avatarLabel', 'Profilbild / Logo')}
                    </label>
                    <FieldVisibilityIndicator field="picture" visibility={visibility} published={published} maxHops={maxHops} onCycle={onCycleVisibility} />
                </div>
                <div className="flex items-center gap-4">
                    <button
                        type="button"
                        onClick={() => avatarInputRef.current?.click()}
                        aria-label={t('marketplace.avatarUpload', 'Bild auswählen')}
                        title={t('marketplace.avatarUpload', 'Bild auswählen')}
                        data-testid="avatar-upload-trigger"
                        className="relative group w-24 h-24 rounded-full shrink-0 cursor-pointer focus:outline-none focus:ring-2 focus:ring-theme-primary/40"
                    >
                        <span className="w-full h-full rounded-full overflow-hidden border border-theme-subtle bg-theme-primary/10 text-theme-primary flex items-center justify-center shadow-xs block">
                            {safeAvatarUri ? (
                                <img
                                    src={safeAvatarUri}
                                    alt="Avatar"
                                    className="w-full h-full object-cover rounded-full"
                                />
                            ) : (
                                <User size={36} className="text-theme-primary/60" />
                            )}
                        </span>
                        <span
                            aria-hidden="true"
                            className="absolute bottom-0 right-0 w-7 h-7 rounded-full bg-theme-primary text-white border-2 border-white flex items-center justify-center shadow-sm group-hover:scale-105 transition-transform"
                        >
                            <Camera size={13} />
                        </span>
                    </button>
                    <div className="space-y-1.5 flex-1 min-w-0">
                        <div className="flex items-center gap-2 flex-wrap">
                            <input
                                ref={avatarInputRef}
                                type="file"
                                accept="image/*"
                                data-testid="avatar-file-input"
                                onChange={handleAvatarFileChange}
                                className="hidden"
                            />
                            <Button
                                type="button"
                                size="xs"
                                variant="outline"
                                onClick={() => avatarInputRef.current?.click()}
                                className="flex items-center gap-1.5"
                            >
                                <Upload size={13} />
                                <span>{t('marketplace.avatarUpload', 'Bild auswählen')}</span>
                            </Button>
                            {profile.pictureUrl && (
                                <Button
                                    type="button"
                                    size="xs"
                                    variant="secondary"
                                    data-testid="avatar-remove-btn"
                                    onClick={() => onProfileChange((prev) => ({ ...prev, pictureUrl: undefined }))}
                                >
                                    {t('marketplace.avatarRemove', 'Entfernen')}
                                </Button>
                            )}
                        </div>
                        <p className="text-[10px] text-theme-light leading-snug">
                            {t('marketplace.avatarHint', 'Wird quadratisch auf 96×96 Pixel zugeschnitten (WebP/JPEG, max. 4 KB).')}
                        </p>
                    </div>
                </div>
            </div>

            {geoSlot}

            <div className="space-y-1.5 pt-2 border-t border-theme-subtle/50">
                <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                    <label className="text-[11px] font-bold text-theme-secondary">
                        {t('profile.organization', 'Organisation / Betrieb')}
                    </label>
                    <FieldVisibilityIndicator field="organization" visibility={visibility} published={published} maxHops={maxHops} onCycle={onCycleVisibility} />
                </div>
                <Input
                    placeholder={t('profile.organizationPlaceholder', 'z. B. Naturwerkstatt')}
                    value={profile.organization || ''}
                    maxLength={100}
                    onChange={(e) => onProfileChange({ ...profile, organization: e.target.value })}
                />
            </div>

            <div className="space-y-1.5">
                <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                    <label className="text-[11px] font-bold text-theme-secondary">
                        {t('profile.community', 'Gemeinschaft')}
                    </label>
                    <FieldVisibilityIndicator field="community" visibility={visibility} published={published} maxHops={maxHops} onCycle={onCycleVisibility} />
                </div>
                <Input
                    placeholder={t('profile.communityPlaceholder', 'z. B. Tauschring, Verein, Nachbarschaft (optional)')}
                    value={profile.community || ''}
                    maxLength={100}
                    onChange={(e) => onProfileChange({ ...profile, community: e.target.value })}
                />
            </div>

            <div className="space-y-1.5">
                <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
                    <label
                        htmlFor="profile-gender"
                        className="text-[11px] font-bold text-theme-secondary"
                    >
                        {t('profile.gender', 'Geschlecht')}
                    </label>
                    <FieldVisibilityIndicator field="gender" visibility={visibility} published={published} maxHops={maxHops} onCycle={onCycleVisibility} />
                </div>
                <select
                    id="profile-gender"
                    data-testid="profile-gender-select"
                    value={normalizeProfileGender(profile.gender)}
                    onChange={(e) =>
                        onProfileChange((prev) => ({
                            ...prev,
                            gender: e.target.value || undefined,
                        }))
                    }
                    className="w-full bg-white border border-theme-subtle rounded-xl px-3 py-2 text-xs font-bold text-theme-secondary focus:ring-2 focus:ring-theme-primary/10 outline-none"
                >
                    <option value="">{t('gender.notKnown', 'Nicht bekannt')}</option>
                    <option value="1">{t('gender.male', 'Männlich')}</option>
                    <option value="2">{t('gender.female', 'Weiblich')}</option>
                    <option value="9">{t('gender.notApplicable', 'Nicht zutreffend')}</option>
                </select>
            </div>
        </div>
    );
};
