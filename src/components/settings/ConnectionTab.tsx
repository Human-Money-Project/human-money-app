// src/components/settings/ConnectionTab.tsx
import React, { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Radio } from 'lucide-react';
import { AppConfigDto } from '../../types';
import { ProtectActionFn } from '../../utils/fileIo';
import { marketService } from '../../services/marketService';
import { SYNC_STATUS_UPDATED_EVENT } from '../../utils/syncEvents';
import { AutoSyncSummaryCard } from './AutoSyncSummaryCard';
import { SyncServiceSettingsCard } from './SyncServiceSettingsCard';
import { ReachPresetSelector, ReachSyncExpertControls } from './ReachPresetSelector';
import { CardVisibilityStatusRow } from './CardVisibilityStatusRow';
import { AllowInquiriesToggle } from './AllowInquiriesToggle';
import { Advanced } from '../ui/Advanced';
import { Card } from '../ui/Card';
import { Disclosure } from '../ui/Disclosure';
import { HelpIcon } from '../ui/HelpIcon';

export interface ConnectionTabProps {
    config: AppConfigDto | null;
    protectAction?: ProtectActionFn;
    onConfigUpdated?: (newConfig: AppConfigDto) => void;
    simpleSyncDisclosureOpen?: boolean;
    onSimpleSyncDisclosureOpenChange?: (open: boolean) => void;
}

export const ConnectionTab: React.FC<ConnectionTabProps> = ({
    config,
    protectAction,
    onConfigUpdated,
    simpleSyncDisclosureOpen,
    onSimpleSyncDisclosureOpenChange,
}) => {
    const { t } = useTranslation();
    const [reachRefreshKey, setReachRefreshKey] = useState(0);
    const [hasNoConnectedPostbox, setHasNoConnectedPostbox] = useState(false);
    const [localDisclosureOpen, setLocalDisclosureOpen] = useState<boolean | undefined>(undefined);
    const reachRefreshToken = `${reachRefreshKey}:${String(config?.uiPreferences.wotShareViaSync ?? '')}`;

    useEffect(() => {
        let active = true;
        const refreshConnected = () => {
            if (typeof marketService?.getSyncOverviewStatus !== 'function') return;
            Promise.resolve(marketService.getSyncOverviewStatus())
                .then((ov) => {
                    if (active && ov && (ov.connectedCount ?? 0) === 0) {
                        setHasNoConnectedPostbox(true);
                    }
                })
                .catch(() => {});
        };
        refreshConnected();
        window.addEventListener(SYNC_STATUS_UPDATED_EVENT, refreshConnected);
        return () => {
            active = false;
            window.removeEventListener(SYNC_STATUS_UPDATED_EVENT, refreshConnected);
        };
    }, []);

    const effectiveSimpleDisclosureOpen =
        simpleSyncDisclosureOpen ?? localDisclosureOpen ?? hasNoConnectedPostbox;

    return (
        <div
            id="settings-sync-section"
            className="space-y-6 animate-in fade-in slide-in-from-bottom-4 duration-500"
        >
            <AutoSyncSummaryCard
                config={config}
                onConfigUpdated={onConfigUpdated}
            />
            <div id="settings-connection-section">
                <Advanced
                    fallback={
                        <Disclosure
                            title={t('settings.manageSyncServicesSimpleToggle', 'Online-Postfächer verwalten')}
                            open={effectiveSimpleDisclosureOpen}
                            onOpenChange={(open) => {
                                setLocalDisclosureOpen(open);
                                onSimpleSyncDisclosureOpenChange?.(open);
                            }}
                            toggleTestId="simple-manage-syncs-toggle"
                        >
                            <SyncServiceSettingsCard
                                config={config}
                                onConfigUpdated={onConfigUpdated}
                            />
                        </Disclosure>
                    }
                >
                    <SyncServiceSettingsCard
                        config={config}
                        onConfigUpdated={onConfigUpdated}
                    />
                </Advanced>
            </div>
            <div id="settings-reach-section">
                <Card
                    header={
                        <div className="flex items-center gap-2">
                            <Radio size={18} className="text-theme-primary" />
                            <span className="font-black text-xs uppercase tracking-widest">
                                {t('help.visibilityReach.title')}
                            </span>
                            <HelpIcon topic="visibilityReach" size={14} />
                        </div>
                    }
                >
                    <CardVisibilityStatusRow />
                    <div className="border-t border-theme-subtle/50 pt-4 mt-4">
                        <ReachPresetSelector
                            scope="wot"
                            protectAction={protectAction}
                            refreshTrigger={reachRefreshToken}
                            onChanged={() => setReachRefreshKey((k) => k + 1)}
                        />
                    </div>
                    <div className="border-t border-theme-subtle/50 pt-4 mt-4">
                        <AllowInquiriesToggle
                            protectAction={protectAction}
                            inputId="settingsAllowInquiries"
                            testId="settings-allow-inquiries-toggle"
                        />
                    </div>
                    <Advanced>
                        <ReachSyncExpertControls
                            protectAction={protectAction}
                            refreshTrigger={reachRefreshToken}
                            onChanged={() => setReachRefreshKey((k) => k + 1)}
                        />
                    </Advanced>
                </Card>
            </div>
        </div>
    );
};

export default ConnectionTab;
