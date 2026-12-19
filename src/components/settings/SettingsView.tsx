// src/components/SettingsView.tsx
import { useState, useEffect, useRef, useCallback } from 'react';
import { useTranslation } from 'react-i18next';
import { settingsService } from '../../services/settingsService';
import { authService } from '../../services/authService';
import { useSession } from '../../context/SessionContext';
import { useOptionalNavigation } from '../../context/NavigationContext';
import { translateError, stringifyError } from '../../utils/errorHelper';
import { logger } from '../../utils/log';
import { tourBridge, SettingsTabId } from '../../utils/tourBridge';
import { SettingsSection } from '../../types';

import { PageLayout } from '../ui/PageLayout';
import { SegmentedTabs } from '../ui/SegmentedTabs';
import { AlertBanner } from '../ui/AlertBanner';
import { Advanced } from '../ui/Advanced';
import { UiModeToggle } from '../ui/UiModeToggle';
import { ProfileTab } from './ProfileTab';
import { SecurityBackupTab } from './SecurityBackupTab';
import { ConnectionTab } from './ConnectionTab';
import { AdvancedTab } from './AdvancedTab';
import {
    CONSUMER_SYNC_DRAFT_KEY,
    HUMOCO_SYNC_DRAFT_UPDATED_EVENT,
    getSessionDraft,
} from './sync/syncHelpers';
import { profileService } from '../../services/profileService';
import { AppConfigDto, SecurityPolicyPatch, UiPreferencesPatch } from '../../types';

import {
    User,
    Shield,
    Cloud,
    Settings as SettingsIcon,
} from 'lucide-react';

export type SettingsActiveTab = 'profile' | 'security' | 'connection' | 'advanced';

interface SettingsViewProps {
    onBack: () => void;
}

export function SettingsView({ onBack }: SettingsViewProps) {
    const { t } = useTranslation();
    const { protectAction, lockSession, refreshSessionStatus } = useSession();
    const nav = useOptionalNavigation();
    const appVersion = nav?.appVersion || '0.3.0';

    const [config, setConfig] = useState<AppConfigDto | null>(null);
    const configRef = useRef<AppConfigDto | null>(null);
    const [localInstanceId, setLocalInstanceId] = useState('');
    const [userId, setUserId] = useState('');
    const [isLoading, setIsLoading] = useState(true);
    const [error, setError] = useState('');
    const [devFeedback, setDevFeedback] = useState('');

    const [activeTab, setActiveTab] = useState<SettingsActiveTab>('profile');
    const [initialOpenSection, setInitialOpenSection] = useState<'network' | 'standards' | undefined>(
        undefined
    );
    const [devClickCount, setDevClickCount] = useState(0);
    const [hasQuickPin, setHasQuickPin] = useState(false);
    const [simpleSyncDisclosureOpen, setSimpleSyncDisclosureOpen] = useState(() =>
        Boolean(
            nav?.appState.view === 'settings' &&
                nav.appState.initialSection === 'sync' &&
                getSessionDraft(CONSUMER_SYNC_DRAFT_KEY)
        )
    );

    useEffect(() => {
        if (typeof window === 'undefined') return;
        const onDraftUpdated = (ev: Event) => {
            const detail = (ev as CustomEvent<{ key?: string; value?: string }>).detail;
            if (detail?.key === CONSUMER_SYNC_DRAFT_KEY && detail.value) {
                setSimpleSyncDisclosureOpen(true);
            }
        };
        window.addEventListener(HUMOCO_SYNC_DRAFT_UPDATED_EVENT, onDraftUpdated);
        return () => window.removeEventListener(HUMOCO_SYNC_DRAFT_UPDATED_EVENT, onDraftUpdated);
    }, []);

    const updateConfigState = useCallback(
        (updater: AppConfigDto | ((prev: AppConfigDto | null) => AppConfigDto | null)) => {
            const next =
                typeof updater === 'function' ? updater(configRef.current) : updater;
            configRef.current = next;
            setConfig(next);
            return next;
        },
        []
    );

    const handlePatchUiPreferences = useCallback(
        async (patch: UiPreferencesPatch) => {
            const prevConfig = configRef.current;
            if (prevConfig) {
                updateConfigState({
                    ...prevConfig,
                    uiPreferences: { ...prevConfig.uiPreferences, ...patch },
                });
            }
            setError('');
            try {
                const updatedUi = await protectAction(async (password) => {
                    return await settingsService.patchUiPreferences(patch, password || undefined);
                });
                if (updatedUi) {
                    updateConfigState((cur) => (cur ? { ...cur, uiPreferences: updatedUi } : cur));
                }
            } catch (e) {
                configRef.current = prevConfig;
                setConfig(prevConfig);
                const msg = t('settings.saveFailed', { error: translateError(e, t) });
                logger.error(`Failed to save settings: ${stringifyError(e)}`);
                setError(msg);
            }
        },
        [protectAction, t, updateConfigState]
    );

    const handlePatchSecurityPolicy = useCallback(
        async (patch: SecurityPolicyPatch): Promise<boolean> => {
            const prevConfig = configRef.current;
            setError('');
            try {
                const updatedPolicy = await protectAction(
                    async (password) => {
                        return await settingsService.patchSecurityPolicy(
                            patch,
                            password || undefined,
                        );
                    },
                    { requireFullAccess: true },
                );
                if (!updatedPolicy) {
                    return false;
                }
                updateConfigState((cur) =>
                    cur
                        ? { ...cur, securityPolicy: updatedPolicy }
                        : cur,
                );
                if (updatedPolicy.sessionTimeoutSeconds === 0) {
                    await lockSession?.();
                }
                if (
                    'sessionTimeoutSeconds' in patch ||
                    'autoLogoutSeconds' in patch ||
                    'autoLogoutOnHide' in patch
                ) {
                    await refreshSessionStatus?.();
                }
                return true;
            } catch (e) {
                configRef.current = prevConfig;
                setConfig(prevConfig);
                const msg = t('settings.saveFailed', { error: translateError(e, t) });
                logger.error(`Failed to save settings: ${stringifyError(e)}`);
                setError(msg);
                return false;
            }
        },
        [lockSession, protectAction, refreshSessionStatus, t, updateConfigState]
    );

    // Deep link section mapping (only reacts when route changes so loading completion
    // cannot override SegmentedTabs mode normalization)
    useEffect(() => {
        if (nav?.appState.view !== 'settings') return;
        const state = nav.appState as {
            view: 'settings';
            initialSection?: SettingsSection;
        };
        if (state.initialSection) {
            const sec = state.initialSection;
            if (sec === 'profile') {
                setActiveTab('profile');
                setInitialOpenSection(undefined);
            } else if (sec === 'security' || sec === 'backup' || sec === 'access') {
                setActiveTab('security');
                setInitialOpenSection(undefined);
            } else if (sec === 'connection' || sec === 'sync' || sec === 'reach') {
                setActiveTab('connection');
                setInitialOpenSection(undefined);
                if (sec === 'sync' && getSessionDraft(CONSUMER_SYNC_DRAFT_KEY)) {
                    setSimpleSyncDisclosureOpen(true);
                }
            } else if (sec === 'advanced' || sec === 'network' || sec === 'standards') {
                setActiveTab('advanced');
                setInitialOpenSection(
                    sec === 'network' ? 'network' : sec === 'standards' ? 'standards' : undefined
                );
            } else {
                setInitialOpenSection(undefined);
            }
        } else {
            setInitialOpenSection(undefined);
        }
    }, [nav?.appState]);

    // Scroll to deep-linked section once settings finish loading
    useEffect(() => {
        if (isLoading || nav?.appState.view !== 'settings') return;
        const state = nav.appState as {
            view: 'settings';
            initialSection?: SettingsSection;
        };
        if (!state.initialSection) return;
        const sec = state.initialSection;
        const timer = setTimeout(() => {
            if (typeof document !== 'undefined') {
                const el = document.getElementById(`settings-${sec}-section`);
                if (el && typeof el.scrollIntoView === 'function') {
                    el.scrollIntoView({ behavior: 'smooth', block: 'center' });
                }
            }
        }, 100);
        return () => clearTimeout(timer);
    }, [nav?.appState, isLoading]);

    // Tour bridge tab registration
    useEffect(() => {
        tourBridge.registerSettingsTabSetter((tab: SettingsTabId) => {
            if (tab === 'profile') {
                setActiveTab('profile');
            } else if (tab === 'security') {
                setActiveTab('security');
            } else if (tab === 'connection') {
                setActiveTab('connection');
            } else if (tab === 'advanced') {
                setActiveTab('advanced');
            }
        });
        return () => {
            tourBridge.registerSettingsTabSetter(null);
        };
    }, []);

    // Reset feedback when active tab changes
    useEffect(() => {
        setError('');
        setDevFeedback('');
    }, [activeTab]);

    useEffect(() => {
        let active = true;
        async function fetchSettings() {
            try {
                logger.info('SettingsView: Fetching current config.');
                const currentConfig = await settingsService.getConfig();
                if (!active) return;
                updateConfigState(currentConfig);

                const deviceId = await authService.getLocalInstanceId().catch(() => '');
                if (!active) return;
                setLocalInstanceId(deviceId);

                const currentUserId = await profileService.getUserId().catch(() => '');
                if (!active) return;
                setUserId(currentUserId);
            } catch (e) {
                if (active) {
                    const msg = t('settings.loadFailed', { error: translateError(e, t) });
                    logger.error(`Failed to load settings: ${stringifyError(e)}`);
                    setError(msg);
                }
            } finally {
                if (active) setIsLoading(false);
            }
        }
        fetchSettings();
        return () => {
            active = false;
        };
    }, [t, updateConfigState]);

    const handleDevModeClick = () => {
        if (configRef.current?.securityPolicy.devModeUnlocked) return;
        const nextCount = devClickCount + 1;
        setDevClickCount(nextCount);
        if (nextCount >= 7) {
            void (async () => {
                const ok = await handlePatchSecurityPolicy({ devModeUnlocked: true });
                if (ok) {
                    logger.info('SettingsView: Dev mode unlocked via 7 clicks.');
                    setDevFeedback(t('settings.devModeUnlockedToast'));
                    setTimeout(() => setDevFeedback(''), 3000);
                }
            })();
        }
    };

    const isDevUnlocked = !!config?.securityPolicy.devModeUnlocked;

    if (isLoading) {
        return (
            <div className="py-20 text-center animate-pulse text-theme-light font-black uppercase tracking-[0.2em]">
                {t('settings.configuringEnvironment')}
            </div>
        );
    }

    return (
        <PageLayout
            title={t('settings.systemPreferencesTitle')}
            description={t('settings.systemPreferencesDescription')}
            onBack={onBack}
        >
            <div className="max-w-4xl mx-auto space-y-6">
                {error && <AlertBanner variant="error">{error}</AlertBanner>}
                {devFeedback && <AlertBanner variant="success">{devFeedback}</AlertBanner>}

                <div
                    id="settings-view-section"
                    className="px-4 py-3 rounded-2xl bg-white border border-theme-subtle shadow-sm"
                >
                    <UiModeToggle variant="bar" />
                </div>

                <div>
                    <SegmentedTabs<SettingsActiveTab>
                        fullWidth
                        className="mb-6"
                        activeTab={activeTab}
                        onChange={setActiveTab}
                        tabs={[
                            { id: 'profile', label: t('settings.tabProfile'), icon: <User size={14} /> },
                            { id: 'security', label: t('settings.tabSecurityBackup'), icon: <Shield size={14} /> },
                            { id: 'connection', label: t('settings.tabConnection'), icon: <Cloud size={14} /> },
                            {
                                id: 'advanced',
                                label: t('settings.tabAdvanced'),
                                icon: <SettingsIcon size={14} />,
                                advancedOnly: true,
                            },
                        ]}
                    />

                    {activeTab === 'profile' && (
                        <ProfileTab
                            userId={userId}
                            config={config}
                            onPatchSecurityPolicy={handlePatchSecurityPolicy}
                            onConfigUpdated={updateConfigState}
                            appVersion={appVersion}
                            isDevUnlocked={isDevUnlocked}
                            initialOpenSection={initialOpenSection}
                        />
                    )}

                    {activeTab === 'security' && (
                        <SecurityBackupTab
                            config={config}
                            hasQuickPin={hasQuickPin}
                            onPinStatusChange={setHasQuickPin}
                            onPatchSecurityPolicy={handlePatchSecurityPolicy}
                            onConfigUpdated={updateConfigState}
                        />
                    )}

                    {activeTab === 'connection' && (
                        <ConnectionTab
                            config={config}
                            protectAction={protectAction}
                            onPatchUiPreferences={handlePatchUiPreferences}
                            onConfigUpdated={updateConfigState}
                            simpleSyncDisclosureOpen={simpleSyncDisclosureOpen}
                            onSimpleSyncDisclosureOpenChange={setSimpleSyncDisclosureOpen}
                        />
                    )}

                    {activeTab === 'advanced' && (
                        <Advanced>
                            <AdvancedTab
                                config={config}
                                onConfigUpdated={updateConfigState}
                                localInstanceId={localInstanceId}
                                appVersion={appVersion}
                                isDevUnlocked={isDevUnlocked}
                                onDevClick={handleDevModeClick}
                                initialOpenSection={initialOpenSection}
                            />
                        </Advanced>
                    )}
                </div>
            </div>
        </PageLayout>
    );
}
