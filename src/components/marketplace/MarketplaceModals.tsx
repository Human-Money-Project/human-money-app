import { useTranslation } from 'react-i18next';
import type {
    Ad,
    AppState,
    FrontendAdInput,
    FrontendMyAd,
    FrontendMyMarketProfile,
    FrontendSaveMyMarketProfileRequest,
} from '../../types';
import { MAX_ADS_PER_CARD } from '../../utils/adEventFormat';
import { openOwnProfileEditor } from '../../utils/syncEvents';
import { ConfirmationModal } from '../ui/ConfirmationModal';
import { QuickContactModal } from '../profile/QuickContactModal';
import { AdEditorModal } from './AdEditorModal';
import { ProfileCardEditor } from './ProfileCardEditor';
import { RenewAdModal } from './RenewAdModal';
import { ShareCardModal } from './ShareCardModal';

interface MarketplaceModalsProps {
    myProfile: FrontendMyMarketProfile | null;
    currentProfile: FrontendMyMarketProfile;
    activePublishedMyAdsCount: number;
    isCreateAdOpen: boolean;
    editingAd: Ad | FrontendMyAd | null;
    renewingAd: FrontendMyAd | null;
    isProfileEditorOpen: boolean;
    isShareModalOpen: boolean;
    isImportModalOpen: boolean;
    isPublishPromptOpen: boolean;
    onCloseAdEditor: () => void;
    onSaveAd: (input: FrontendAdInput) => Promise<void>;
    onEnableInquiries?: () => Promise<void>;
    onCloseRenewModal: () => void;
    onRenewAd: (id: string, durationDays: number) => Promise<void>;
    onCloseProfileEditor: () => void;
    onSaveProfile: (req: FrontendSaveMyMarketProfileRequest) => Promise<void>;
    onCloseShareModal: () => void;
    onCloseImportModal: () => void;
    onCancelPublishPrompt: () => void;
    onConfirmPublishAndAd: () => Promise<void>;
    onNavigate?: (state: AppState) => void;
}

export function MarketplaceModals({
    myProfile,
    currentProfile,
    activePublishedMyAdsCount,
    isCreateAdOpen,
    editingAd,
    renewingAd,
    isProfileEditorOpen,
    isShareModalOpen,
    isImportModalOpen,
    isPublishPromptOpen,
    onCloseAdEditor,
    onSaveAd,
    onEnableInquiries,
    onCloseRenewModal,
    onRenewAd,
    onCloseProfileEditor,
    onSaveProfile,
    onCloseShareModal,
    onCloseImportModal,
    onCancelPublishPrompt,
    onConfirmPublishAndAd,
    onNavigate,
}: MarketplaceModalsProps) {
    const { t } = useTranslation();

    return (
        <>
            <AdEditorModal
                isOpen={isCreateAdOpen || !!editingAd}
                onClose={onCloseAdEditor}
                onSave={onSaveAd}
                editingAd={editingAd}
                activeAdsCount={activePublishedMyAdsCount}
                maxAds={MAX_ADS_PER_CARD}
                cardPublished={currentProfile.published}
                onOpenProfileEditor={() => {
                    onCloseAdEditor();
                    openOwnProfileEditor({ expandSharing: true });
                }}
                allowInquiries={currentProfile.allowInquiries}
                onEnableInquiries={onEnableInquiries}
                ownerDid={currentProfile?.profile?.id}
                mediaMaxBytes={currentProfile?.mediaMaxBytes}
                mediaMaxCount={currentProfile?.mediaMaxCount}
                mediaUsedCount={currentProfile?.mediaUsedCount}
            />

            <RenewAdModal
                isOpen={!!renewingAd}
                onClose={onCloseRenewModal}
                ad={renewingAd}
                onRenew={onRenewAd}
            />

            {myProfile && (
                <ProfileCardEditor
                    isOpen={isProfileEditorOpen}
                    onClose={onCloseProfileEditor}
                    myProfile={myProfile}
                    onSave={onSaveProfile}
                />
            )}

            <ShareCardModal
                isOpen={isShareModalOpen}
                onClose={onCloseShareModal}
                title={t('marketplace.shareOwnCardTitle', 'Meine Visitenkarte teilen')}
                subtitle={t(
                    'marketplace.shareOwnCardSubtitle',
                    'Sichere Datei oder QR-Code zum Austausch',
                )}
                fileWire={currentProfile.fileWire}
                shareUri={currentProfile.shareUri}
                qrSvg={currentProfile.qrSvg}
                did={currentProfile.profile.id}
                qrIsPartial={currentProfile.qrIsPartial}
            />

            <QuickContactModal
                isOpen={isImportModalOpen}
                onClose={onCloseImportModal}
                initialMode="receive"
                onNavigate={onNavigate}
            />

            <ConfirmationModal
                isOpen={isPublishPromptOpen}
                onCancel={onCancelPublishPrompt}
                onConfirm={onConfirmPublishAndAd}
                title={t('marketplace.publishCardBeforeAdTitle', 'Visitenkarte veröffentlichen?')}
                description={t(
                    'marketplace.publishCardAndAdDesc',
                    'Um dieses Inserat für andere sichtbar zu machen, muss auch deine Visitenkarte veröffentlicht sein. Möchtest du Visitenkarte und Inserat jetzt veröffentlichen?',
                )}
                confirmText={t('marketplace.publishCardAndAdBtn', 'Beides veröffentlichen')}
                cancelText={t('common.cancel', 'Abbrechen')}
            />
        </>
    );
}
