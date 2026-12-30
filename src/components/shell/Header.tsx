// src/components/Header.tsx
import React, { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { QrCode } from "lucide-react";
import logo from "../../assets/logo.png";
import { useNavigation } from "../../context/NavigationContext";
import { useSession } from "../../context/SessionContext";
import { useContactResolver } from "../../hooks/useContactResolver";
import { marketService } from "../../services/marketService";
import { isOfflineStartChosen } from "../../utils/setupChecklist";
import {
    OPEN_QUICK_CONTACT_EVENT,
    SETUP_CHECKLIST_UPDATED_EVENT,
    SYNC_STATUS_UPDATED_EVENT,
} from "../../utils/syncEvents";
import type { FrontendSyncOverviewStatus } from "../../types";
import { StatusChip } from "./StatusChip";
import { NotificationBell } from "./NotificationBell";
import { INTERNAL_VIEWS, VIEW_TITLE_KEYS, resolveHeaderTitleKey } from "./shellRoutes";
import { QuickContactModal } from "../profile/QuickContactModal";

export { VIEW_TITLE_KEYS, resolveHeaderTitleKey };

const HEADER_FIRST_CONTACT_HINT_PREFIX = "humoco_header_first_contact_hint_dismissed_";

const AuthenticatedHeader: React.FC = () => {
    const { t } = useTranslation();
    const { appState, navigate, setSidebarOpen } = useNavigation();
    const { folderName, profileName } = useSession();
    const { contacts, isLoading: contactsLoading, hasLoaded: contactsLoaded } = useContactResolver();

    const [isQuickModalOpen, setIsQuickModalOpen] = useState(false);
    const [quickModalMode, setQuickModalMode] = useState<"share" | "receive">("share");

    const profileScope = folderName || profileName;
    const hintStorageKey = profileScope ? `${HEADER_FIRST_CONTACT_HINT_PREFIX}${profileScope}` : null;
    const [isHintDismissed, setIsHintDismissed] = useState<boolean>(() => {
        if (!hintStorageKey) return true;
        try {
            return localStorage.getItem(hintStorageKey) === "true";
        } catch {
            return false;
        }
    });

    useEffect(() => {
        if (!hintStorageKey) {
            setIsHintDismissed(true);
            return;
        }
        try {
            setIsHintDismissed(localStorage.getItem(hintStorageKey) === "true");
        } catch {
            setIsHintDismissed(false);
        }
    }, [hintStorageKey]);

    const dismissHint = useCallback(() => {
        setIsHintDismissed(true);
        if (!hintStorageKey) return;
        try {
            localStorage.setItem(hintStorageKey, "true");
        } catch {
            // ignore best-effort storage
        }
    }, [hintStorageKey]);

    useEffect(() => {
        const handleOpenQuick = (e: Event) => {
            const custom = e as CustomEvent<{ mode?: "share" | "receive" } | undefined>;
            const mode = custom.detail?.mode === "receive" ? "receive" : "share";
            if (mode === "share") {
                dismissHint();
            }
            setQuickModalMode(mode);
            setIsQuickModalOpen(true);
        };
        window.addEventListener(OPEN_QUICK_CONTACT_EVENT, handleOpenQuick);
        return () => {
            window.removeEventListener(OPEN_QUICK_CONTACT_EVENT, handleOpenQuick);
        };
    }, [dismissHint]);

    const [offlineState, setOfflineState] = useState<{ scope: string; chosen: boolean }>(() => ({
        scope: profileScope,
        chosen: isOfflineStartChosen(profileScope),
    }));
    const [syncState, setSyncState] = useState<{ scope: string; count: number | null }>({
        scope: profileScope,
        count: null,
    });
    const syncOverviewSeqRef = useRef(0);

    const offlineModeChosen =
        offlineState.scope === profileScope
            ? offlineState.chosen
            : isOfflineStartChosen(profileScope);
    const syncConnectedCount = syncState.scope === profileScope ? syncState.count : null;

    useEffect(() => {
        syncOverviewSeqRef.current += 1;
        setOfflineState({ scope: profileScope, chosen: isOfflineStartChosen(profileScope) });
        setSyncState({ scope: profileScope, count: null });
    }, [profileScope]);

    useEffect(() => {
        const handleChecklistUpdate = () => {
            setOfflineState({ scope: profileScope, chosen: isOfflineStartChosen(profileScope) });
        };
        const handleSyncStatusUpdated = (e: Event) => {
            const detail = (e as CustomEvent<FrontendSyncOverviewStatus | undefined>).detail;
            if (detail && typeof detail.connectedCount === "number") {
                syncOverviewSeqRef.current += 1;
                setSyncState({ scope: profileScope, count: detail.connectedCount });
                return;
            }
            if (!profileScope || typeof marketService?.getSyncOverviewStatus !== "function") {
                return;
            }
            const seq = ++syncOverviewSeqRef.current;
            const requestScope = profileScope;
            Promise.resolve(marketService.getSyncOverviewStatus())
                .then((overview) => {
                    if (seq === syncOverviewSeqRef.current && overview && typeof overview.connectedCount === "number") {
                        setSyncState({ scope: requestScope, count: overview.connectedCount });
                    }
                })
                .catch(() => {});
        };
        window.addEventListener(SETUP_CHECKLIST_UPDATED_EVENT, handleChecklistUpdate);
        window.addEventListener(SYNC_STATUS_UPDATED_EVENT, handleSyncStatusUpdated);
        return () => {
            syncOverviewSeqRef.current += 1;
            window.removeEventListener(SETUP_CHECKLIST_UPDATED_EVENT, handleChecklistUpdate);
            window.removeEventListener(SYNC_STATUS_UPDATED_EVENT, handleSyncStatusUpdated);
        };
    }, [profileScope]);

    const titleKey = resolveHeaderTitleKey(appState);
    const needsFirstContact = contactsLoaded && !contactsLoading && contacts.length === 0;
    const onboardingEligible =
        appState.view === "logged_in" &&
        needsFirstContact &&
        !isHintDismissed &&
        !isQuickModalOpen &&
        Boolean(profileScope);

    useEffect(() => {
        if (!onboardingEligible || offlineModeChosen || syncConnectedCount !== null) return;
        if (typeof marketService?.getSyncOverviewStatus !== "function") return;
        const seq = ++syncOverviewSeqRef.current;
        const requestScope = profileScope;
        Promise.resolve(marketService.getSyncOverviewStatus())
            .then((overview) => {
                if (seq === syncOverviewSeqRef.current && overview && typeof overview.connectedCount === "number") {
                    setSyncState({ scope: requestScope, count: overview.connectedCount });
                }
            })
            .catch(() => {});
    }, [onboardingEligible, offlineModeChosen, syncConnectedCount, profileScope]);

    const syncStepDone = offlineModeChosen || (syncConnectedCount !== null && syncConnectedCount > 0);
    const showFirstContactHint = onboardingEligible && syncStepDone;

    return (
        <header className="relative shrink-0 z-30 flex min-h-16 pt-[env(safe-area-inset-top,0px)] items-center justify-between gap-2 border-b border-theme-subtle bg-white px-2.5 sm:px-4 md:px-6 shadow-xs">
            <div className="flex items-center gap-1.5 sm:gap-3 flex-1 min-w-0 overflow-hidden">
                <button
                    onClick={() => setSidebarOpen(true)}
                    className="rounded-xl p-1.5 sm:p-2 text-theme-secondary hover:bg-bg-app focus:outline-none focus:ring-2 focus:ring-theme-accent md:hidden shrink-0"
                    aria-label={t('sidebar.openNavigation', 'Navigation öffnen')}
                >
                    <svg className="h-6 w-6" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth="2" d="M4 6h16M4 12h16M4 18h16"></path>
                    </svg>
                </button>
                <div className="flex items-center gap-1.5 sm:gap-2.5 min-w-0 flex-1">
                    <img src={logo} alt={t('common.logo', 'Logo')} className="w-6 h-6 sm:w-7 sm:h-7 object-contain md:hidden shrink-0" />
                    <h1 className="text-[13px] sm:text-base md:text-lg font-bold text-theme-primary leading-tight line-clamp-2 break-words hyphens-auto min-w-0">
                        {t(titleKey)}
                    </h1>
                </div>
            </div>

            <div className="relative flex items-center gap-1.5 sm:gap-3 shrink-0">
                <button
                    type="button"
                    onClick={() => {
                        dismissHint();
                        setQuickModalMode("share");
                        setIsQuickModalOpen(true);
                    }}
                    data-testid="header-paste-link-btn"
                    title={t("common.shareAndScanTooltip", "Mein Profil teilen oder Link, Code & Datei empfangen")}
                    className={`inline-flex items-center justify-center gap-1.5 min-h-[36px] min-w-[36px] sm:min-h-[40px] sm:min-w-[40px] px-2.5 sm:px-3.5 py-1.5 sm:py-2 rounded-full border text-xs font-bold transition-colors cursor-pointer shadow-xs whitespace-nowrap ${
                        showFirstContactHint
                            ? "border-theme-primary bg-theme-primary text-white hover:bg-theme-primary/90 ring-2 ring-theme-primary/30 animate-pulse motion-reduce:animate-none"
                            : needsFirstContact && syncStepDone
                                ? "border-theme-primary bg-theme-primary text-white hover:bg-theme-primary/90 ring-2 ring-theme-primary/30"
                                : "border-theme-primary/35 bg-theme-primary/10 text-theme-primary hover:bg-theme-primary/15 hover:border-theme-primary/50"
                    }`}
                >
                    <QrCode size={15} className="shrink-0" />
                    <span className="hidden sm:inline lg:hidden">{t("common.shareShortBtn", "Teilen")}</span>
                    <span className="hidden lg:inline">{t("common.shareAndScanBtn", "Teilen & Scannen")}</span>
                </button>
                <NotificationBell />
                <StatusChip />

                {showFirstContactHint && (
                    <div
                        role="status"
                        data-testid="header-share-onboarding-hint"
                        className="absolute right-0 top-full mt-2 z-40 w-64 sm:w-72 max-w-[calc(100vw-1.5rem)] rounded-2xl border border-theme-primary/25 bg-white p-3 shadow-lg flex items-start gap-2.5"
                    >
                        <QrCode size={15} className="shrink-0 text-theme-primary mt-0.5" aria-hidden="true" />
                        <p className="text-xs leading-snug text-theme-secondary flex-1">
                            {t(
                                "contacts.headerFirstContactHint",
                                "Hier verbindest du dich – Start für Zahlungen, Vertrauen & Angebote."
                            )}
                        </p>
                        <button
                            type="button"
                            onClick={dismissHint}
                            data-testid="header-share-onboarding-dismiss-btn"
                            className="shrink-0 rounded-lg bg-theme-primary/10 px-2.5 py-1 text-[11px] font-bold text-theme-primary hover:bg-theme-primary/20 transition-colors cursor-pointer"
                        >
                            {t("common.ok", "OK")}
                        </button>
                    </div>
                )}
            </div>

            <QuickContactModal
                isOpen={isQuickModalOpen}
                initialMode={quickModalMode}
                onClose={() => setIsQuickModalOpen(false)}
                onNavigate={navigate}
            />
        </header>
    );
};

export const Header: React.FC = () => {
    const { appState } = useNavigation();
    const { isAuthenticated } = useSession();

    if (!INTERNAL_VIEWS.includes(appState.view) || !isAuthenticated) {
        return null;
    }

    return <AuthenticatedHeader />;
};

export default Header;
