// src/components/marketplace/MarketplaceOptionsPanel.tsx
import { useState, useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { Store, CloudOff, Settings, Eye } from 'lucide-react';
import { PageOptionsPanel } from '../ui/PageOptionsPanel';
import { Advanced } from '../ui/Advanced';
import { Button } from '../ui/Button';
import { ReachPresetSelector } from '../settings/ReachPresetSelector';
import { CardVisibilityStatusRow } from '../settings/CardVisibilityStatusRow';
import { AllowInquiriesToggle } from '../settings/AllowInquiriesToggle';
import { FrontendMutedMarketPerson, FrontendMyMarketProfile } from '../../types';
import { settingsService } from '../../services/settingsService';
import { useSession } from '../../context/SessionContext';
import { logger } from '../../utils/log';
import { stringifyError, translateError } from '../../utils/errorHelper';
import { truncateUserId } from '../../utils/userIdHelper';

export interface MarketplaceOptionsPanelProps {
    myProfile?: FrontendMyMarketProfile;
    onUpdateMyProfile?: (patch: { validityYears?: number; allowInquiries?: boolean }) => Promise<void>;
    storedCardCount?: number;
    mutedPeople?: FrontendMutedMarketPerson[];
    onUnmutePerson?: (did: string) => Promise<void> | void;
    onSettingsChanged?: () => void;
    onClose?: () => void;
    hasSyncService?: boolean;
    onNavigateToSyncSettings?: () => void;
    className?: string;
}

export function MarketplaceOptionsPanel({
    myProfile,
    onUpdateMyProfile,
    storedCardCount,
    mutedPeople,
    onUnmutePerson,
    onSettingsChanged,
    onClose,
    hasSyncService,
    onNavigateToSyncSettings,
    className = '',
}: MarketplaceOptionsPanelProps) {
    const { t } = useTranslation();
    const { protectAction } = useSession();

    const [marketShowUnknown, setMarketShowUnknown] = useState<boolean>(true);
    const [maxStoredCards, setMaxStoredCards] = useState<number>(2000);
    const [marketSyncEnabled, setMarketSyncEnabled] = useState<boolean>(true);
    const [mediaAutoLoadMaxHops, setMediaAutoLoadMaxHops] = useState<number>(2);
    const [isSaving, setIsSaving] = useState(false);
    const [isUpdatingProfile, setIsUpdatingProfile] = useState(false);
    const [errorMsg, setErrorMsg] = useState<string | null>(null);

    useEffect(() => {
        let isMounted = true;
        settingsService
            .getConfig()
            .then((cfg) => {
                if (isMounted && cfg?.uiPreferences) {
                    setMarketShowUnknown(cfg.uiPreferences.marketShowUnknown ?? true);
                    setMaxStoredCards(cfg.uiPreferences.maxStoredCards ?? 2000);
                    setMarketSyncEnabled(cfg.uiPreferences.marketSyncEnabled ?? true);
                    setMediaAutoLoadMaxHops(cfg.uiPreferences.mediaAutoLoadMaxHops ?? 2);
                }
            })
            .catch((err) => {
                logger.error('Failed to load config in MarketplaceOptionsPanel: ' + stringifyError(err));
            });
        return () => {
            isMounted = false;
        };
    }, []);

    const handleUpdateProfile = async (patch: { validityYears?: number; allowInquiries?: boolean }) => {
        if (!onUpdateMyProfile) return;
        setIsUpdatingProfile(true);
        setErrorMsg(null);
        try {
            await onUpdateMyProfile(patch);
        } catch (err) {
            logger.error('Failed to update profile options in MarketplaceOptionsPanel: ' + stringifyError(err));
            setErrorMsg(translateError(err, t));
        } finally {
            setIsUpdatingProfile(false);
        }
    };

    const patchMarketUiPref = async (
        patch: {
            marketShowUnknown?: boolean;
            maxStoredCards?: number;
            marketSyncEnabled?: boolean;
            mediaAutoLoadMaxHops?: number;
        },
        applyLocal: () => void,
        rollbackLocal: () => void,
        logLabel: string,
    ) => {
        applyLocal();
        try {
            setIsSaving(true);
            setErrorMsg(null);
            await protectAction(async (pwd) => {
                await settingsService.patchUiPreferences(patch, pwd || undefined);
            });
            onSettingsChanged?.();
        } catch (err) {
            rollbackLocal();
            logger.error(`Failed to save ${logLabel}: ` + stringifyError(err));
            setErrorMsg(translateError(err, t));
        } finally {
            setIsSaving(false);
        }
    };

    return (
        <PageOptionsPanel
            title={t('marketplace.optionsTitle', 'Marktplatz-Optionen & Reichweite')}
            icon={<Store size={18} />}
            onClose={onClose}
            className={className}
            data-testid="marketplace-options-panel"
        >
            <div className="space-y-4">
                {errorMsg && (
                    <div className="p-3 bg-rose-50 border border-rose-200 text-rose-700 text-xs rounded-xl flex items-center justify-between">
                        <span>{errorMsg}</span>
                        <button
                            type="button"
                            onClick={() => setErrorMsg(null)}
                            className="text-rose-500 hover:text-rose-700 font-bold ml-2 cursor-pointer"
                        >
                            ×
                        </button>
                    </div>
                )}

                {/* Section 1: Own Business Card & Reachability (Outbound) */}
                {myProfile && onUpdateMyProfile && (
                    <div className="space-y-3 pb-3 border-b border-theme-subtle/40" data-testid="marketplace-options-outbound-section">
                        <div className="flex items-center gap-2">
                            <h5 className="text-xs font-black uppercase tracking-wider text-theme-secondary">
                                {t('marketplace.optionsOutboundSection', 'Meine Visitenkarte & Reichweite')}
                            </h5>
                        </div>

                        {/* Show honest local-only status row when card is unpublished, or reach chain when published */}
                        {myProfile.published ? (
                            <ReachPresetSelector
                                scope="marketplace"
                                initialCardMaxHops={myProfile.maxHops || 2}
                                disabled={isSaving || isUpdatingProfile}
                                protectAction={protectAction}
                                onChanged={() => onSettingsChanged?.()}
                            />
                        ) : (
                            <CardVisibilityStatusRow myProfile={myProfile} />
                        )}

                        {/* Validity of own business card (Expert only) */}
                        <Advanced>
                            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2 pt-2 border-t border-theme-subtle/30">
                                <div className="flex-1 min-w-0 pr-2">
                                    <label htmlFor="validityYearsSelect" className="text-xs font-bold text-theme-secondary block">
                                        {t('marketplace.validityYearsLabel', 'Gültigkeit der Visitenkarte')}
                                    </label>
                                    <p className="text-xs text-theme-light leading-relaxed">
                                        {t('marketplace.validityYearsDesc', 'Gibt an, nach wie vielen Jahren dein Profil erneuert werden muss.')}
                                    </p>
                                </div>
                                <select
                                    id="validityYearsSelect"
                                    data-testid="validity-years-select"
                                    disabled={isSaving || isUpdatingProfile}
                                    value={myProfile.validityYears ?? 2}
                                    onChange={(e) => handleUpdateProfile({ validityYears: Number(e.target.value) })}
                                    className="px-3 py-1.5 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary shrink-0 focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer"
                                >
                                    <option value={1}>{t('marketplace.validityYears1', '1 Jahr')}</option>
                                    <option value={2}>{t('marketplace.validityYears2', '2 Jahre (Standard)')}</option>
                                    <option value={3}>{t('marketplace.validityYears3', '3 Jahre')}</option>
                                </select>
                            </div>
                        </Advanced>

                        {/* Allow general inquiries toggle */}
                        <AllowInquiriesToggle
                            allowInquiries={myProfile.allowInquiries}
                            activePublishedAdsCount={
                                myProfile.ads.filter((a) => a.published && a.status === 'active').length
                            }
                            disabled={isSaving || isUpdatingProfile}
                            onToggle={(next) => handleUpdateProfile({ allowInquiries: next })}
                            inputId="panelAllowInquiries"
                            testId="panel-allow-inquiries-toggle"
                        />
                    </div>
                )}

                {/* Section 2: Marketplace Visibility, Sync & Muted People (Simple & Expert Mode) */}
                <div className="space-y-3 pb-3 border-b border-theme-subtle/40" data-testid="marketplace-options-visibility-section">
                    <div className="flex items-start gap-3 p-3 bg-white/70 border border-theme-subtle rounded-xl hover:border-theme-primary/30 transition-colors">
                        <input
                            type="checkbox"
                            id="panelMarketShowUnknown"
                            checked={marketShowUnknown}
                            disabled={isSaving || isUpdatingProfile}
                            onChange={(e) => {
                                const next = e.target.checked;
                                const prev = marketShowUnknown;
                                void patchMarketUiPref(
                                    { marketShowUnknown: next },
                                    () => setMarketShowUnknown(next),
                                    () => setMarketShowUnknown(prev),
                                    'marketShowUnknown',
                                );
                            }}
                            className="mt-0.5 accent-theme-primary cursor-pointer"
                        />
                        <div className="flex-1">
                            <label
                                htmlFor="panelMarketShowUnknown"
                                className="text-xs font-bold text-theme-secondary leading-relaxed cursor-pointer"
                            >
                                {t('settings.marketShowUnknown')}
                            </label>
                            <label
                                htmlFor="panelMarketShowUnknown"
                                className="block text-xs text-theme-light font-normal cursor-pointer mt-0.5"
                            >
                                {t('settings.marketShowUnknownDesc')}
                            </label>
                        </div>
                    </div>

                    <div className="flex items-start gap-3 p-3 bg-white/70 border border-theme-subtle rounded-xl hover:border-theme-primary/30 transition-colors">
                        <input
                            type="checkbox"
                            id="panelMarketSyncEnabled"
                            data-testid="market-sync-enabled-toggle"
                            checked={marketSyncEnabled}
                            disabled={isSaving || isUpdatingProfile}
                            onChange={(e) => {
                                const next = e.target.checked;
                                const prev = marketSyncEnabled;
                                void patchMarketUiPref(
                                    { marketSyncEnabled: next },
                                    () => setMarketSyncEnabled(next),
                                    () => setMarketSyncEnabled(prev),
                                    'marketSyncEnabled',
                                );
                            }}
                            className="mt-0.5 accent-theme-primary cursor-pointer"
                        />
                        <div className="flex-1">
                            <label
                                htmlFor="panelMarketSyncEnabled"
                                className="text-xs font-bold text-theme-secondary leading-relaxed cursor-pointer"
                            >
                                {t('settings.syncChannelMarketLabel')}
                            </label>
                            <label
                                htmlFor="panelMarketSyncEnabled"
                                className="block text-xs text-theme-light font-normal cursor-pointer mt-0.5"
                            >
                                {t('settings.syncChannelMarketDesc')}
                            </label>
                        </div>
                    </div>

                    {mutedPeople && mutedPeople.length > 0 && (
                        <div
                            className="p-3 bg-white/70 border border-theme-subtle rounded-xl space-y-2"
                            data-testid="marketplace-muted-people-section"
                        >
                            <div className="text-xs font-bold text-theme-secondary">
                                {t('marketplace.mutedPeopleTitle', 'Blockierte Anbieter (Spam-Schutz)')} ({mutedPeople.length})
                            </div>
                            <p className="text-[11px] text-theme-light leading-snug">
                                {t(
                                    'marketplace.mutedPeopleDesc',
                                    'Marktplatz-Einträge dieser Anbieter sind wegen Spam ausgeblendet und werden nicht weitergeleitet. Kontakte und Gutscheine bleiben unberührt.',
                                )}
                            </p>
                            <div className="space-y-1.5 pt-1">
                                {mutedPeople.map((person) => {
                                    const label = person.displayName.trim() || truncateUserId(person.did);
                                    return (
                                        <div
                                            key={person.did}
                                            className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-bg-app border border-theme-subtle/60"
                                            data-testid={`muted-person-row-${person.did}`}
                                        >
                                            <span className="text-xs font-medium text-theme-secondary truncate">
                                                {label}
                                            </span>
                                            {onUnmutePerson && (
                                                <Button
                                                    type="button"
                                                    size="xs"
                                                    variant="outline"
                                                    onClick={() => onUnmutePerson(person.did)}
                                                    data-testid={`unmute-person-btn-${person.did}`}
                                                    className="shrink-0 flex items-center gap-1"
                                                >
                                                    <Eye size={12} />
                                                    <span>{t('marketplace.unmutePersonBtn', 'Blockierung aufheben')}</span>
                                                </Button>
                                            )}
                                        </div>
                                    );
                                })}
                            </div>
                        </div>
                    )}
                </div>

                {/* Section 3: Marketplace Storage & Images (Inbound, Expert only) */}
                <Advanced>
                    <div className="space-y-3" data-testid="marketplace-options-inbound-section">
                        <div className="flex items-center justify-between">
                            <h5 className="text-xs font-black uppercase tracking-wider text-theme-secondary">
                                {t('marketplace.optionsInboundSection', 'Kartenspeicher & Bilder')}
                            </h5>
                            {storedCardCount !== undefined && (
                                <span
                                    className="px-2 py-0.5 rounded-full text-xs font-semibold bg-theme-primary/10 text-theme-primary border border-theme-primary/20"
                                    data-testid="stored-cards-count-badge"
                                >
                                    {`${storedCardCount} / ${maxStoredCards} ${t('settings.storedCardsCountUnit', 'Karten belegt')}`}
                                </span>
                            )}
                        </div>

                        {/* Max Stored Cards Select */}
                        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
                            <div className="flex-1 min-w-0 pr-2">
                                <label htmlFor="maxStoredCardsSelect" className="text-xs font-bold text-theme-secondary block">
                                    {t('settings.maxStoredCards', 'Lokaler Kartenspeicher')}
                                </label>
                                <p className="text-xs text-theme-light leading-relaxed">
                                    {t('settings.maxStoredCardsDesc', 'Abgelaufene Profile werden automatisch entfernt. Bei vollem Speicherplatz weichen zuerst weit entfernte, rein lokale Profile aus dem erweiterten Netzwerk (direkte Kontakte bleiben immer geschützt).')}
                                </p>
                            </div>
                            <select
                                id="maxStoredCardsSelect"
                                data-testid="max-stored-cards-select"
                                disabled={isSaving || isUpdatingProfile}
                                value={maxStoredCards}
                                onChange={(e) => {
                                    const next = Number(e.target.value);
                                    const prev = maxStoredCards;
                                    void patchMarketUiPref(
                                        { maxStoredCards: next },
                                        () => setMaxStoredCards(next),
                                        () => setMaxStoredCards(prev),
                                        'maxStoredCards',
                                    );
                                }}
                                className="px-3 py-1.5 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary shrink-0 focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer"
                            >
                                <option value={500}>{t('settings.maxStoredCards500', 'Sparsam (max. 500 Karten)')}</option>
                                <option value={2000}>{t('settings.maxStoredCards2000', 'Standard (max. 2.000 Karten)')}</option>
                                <option value={5000}>{t('settings.maxStoredCards5000', 'Groß (max. 5.000 Karten)')}</option>
                            </select>
                        </div>

                        {/* Foreign listing images auto-load */}
                        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-2 pt-2 border-t border-theme-subtle/40">
                            <div className="flex-1 min-w-0 pr-2">
                                <label htmlFor="reachMediaAutoLoadSelect" className="text-xs font-bold text-theme-secondary block">
                                    {t('settings.reachCustomMediaLabel', 'Fremde Inserats-Bilder automatisch laden')}
                                </label>
                                <p className="text-xs text-theme-light leading-relaxed">
                                    {t('settings.reachCustomMediaDesc', 'Lädt Fotos auf der Pinnwand bis zu dieser Nähe automatisch. Bilder weiter entfernter Personen werden erst geladen, wenn du sie anklickst.')}
                                </p>
                            </div>
                            <select
                                id="reachMediaAutoLoadSelect"
                                data-testid="media-auto-load-select"
                                disabled={isSaving || isUpdatingProfile}
                                value={mediaAutoLoadMaxHops}
                                onChange={(e) => {
                                    const next = Number(e.target.value);
                                    const prev = mediaAutoLoadMaxHops;
                                    void patchMarketUiPref(
                                        { mediaAutoLoadMaxHops: next },
                                        () => setMediaAutoLoadMaxHops(next),
                                        () => setMediaAutoLoadMaxHops(prev),
                                        'mediaAutoLoadMaxHops',
                                    );
                                }}
                                className="px-3 py-1.5 rounded-xl text-xs font-medium bg-white border border-theme-subtle text-theme-secondary shrink-0 focus:outline-none focus:ring-2 focus:ring-theme-primary/30 cursor-pointer"
                            >
                                <option value={0}>{t('settings.mediaAutoLoad0')}</option>
                                <option value={1}>{t('settings.mediaAutoLoad1')}</option>
                                <option value={2}>{t('settings.mediaAutoLoad2')}</option>
                                <option value={3}>{t('settings.mediaAutoLoad3')}</option>
                            </select>
                        </div>
                    </div>
                </Advanced>

                {/* Sync Service recommendation if not connected */}
                {hasSyncService === false && (
                    <div
                        data-testid="marketplace-sync-recommendation"
                        className="p-3 rounded-xl bg-amber-500/10 border border-amber-500/20 flex flex-col sm:flex-row sm:items-center justify-between gap-3 text-amber-950"
                    >
                        <div className="flex items-start sm:items-center gap-2.5">
                            <CloudOff size={16} className="text-amber-600 shrink-0 mt-0.5 sm:mt-0" />
                            <p className="text-xs font-medium text-amber-900 leading-relaxed">
                                <span className="font-bold text-amber-950">
                                    {t('contacts.syncRecommendationTitle', 'Empfohlen')}:
                                </span>{' '}
                                {t(
                                    'marketplace.syncRecommendationDesc',
                                    'Verbinde ein Online-Postfach, damit deine Visitenkarte, Inserate und Angebote aus deinem Umfeld automatisch im Hintergrund abgeglichen werden.'
                                )}
                            </p>
                        </div>
                        {onNavigateToSyncSettings && (
                            <Button
                                type="button"
                                size="xs"
                                variant="secondary"
                                onClick={onNavigateToSyncSettings}
                                className="self-start sm:self-auto shrink-0 bg-white hover:bg-amber-50 border-amber-200 text-amber-900 font-bold text-xs gap-1.5 shadow-xs"
                            >
                                <Settings size={13} />
                                <span>{t('contacts.connectSyncServiceBtn', 'Online-Postfach verbinden')}</span>
                            </Button>
                        )}
                    </div>
                )}
            </div>
        </PageOptionsPanel>
    );
}

export default MarketplaceOptionsPanel;
