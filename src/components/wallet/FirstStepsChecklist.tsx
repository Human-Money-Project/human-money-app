// src/components/wallet/FirstStepsChecklist.tsx
import React, { useState, useEffect } from "react";
import { useTranslation } from "react-i18next";
import {
    CheckCircle2,
    Circle,
    X,
    HardDrive,
    ShieldCheck,
    UserSquare2,
    UserPlus,
    Cloud,
    KeyRound,
    ArrowRight,
    ListChecks,
} from "lucide-react";
import { Card } from "../ui/Card";
import { Button } from "../ui/Button";
import { ModalShell } from "../ui/ModalShell";
import { ConfirmationModal } from "../ui/ConfirmationModal";
import { useNavigation } from "../../context/NavigationContext";
import { PublicProfile } from "../../types";
import {
    openOwnProfileEditor,
    openQuickContactModal,
    openSetupChecklist,
} from "../../utils/syncEvents";
import {
    evaluateSetupChecklist,
    isOfflineStartChosen,
    setOfflineStartChosen,
    SetupChecklistAction,
    SetupChecklistStep,
    SetupChecklistStepId,
} from "../../utils/setupChecklist";

export const SETUP_STEP_ICONS: Record<
    SetupChecklistStepId,
    React.ComponentType<{ size?: number; className?: string }>
> = {
    backup: HardDrive,
    recovery: ShieldCheck,
    profileCard: UserSquare2,
    contact: UserPlus,
    sync: Cloud,
    quickPin: KeyRound,
};

export interface ExecuteChecklistOptions {
    onConnectStarterSync?: () => void;
}

export function executeSetupChecklistAction(
    action: SetupChecklistAction,
    navigate: ReturnType<typeof useNavigation>["navigate"],
    options?: ExecuteChecklistOptions,
): void {
    if (action.kind === "open_profile_editor") {
        openOwnProfileEditor();
        return;
    }
    if (action.kind === "open_quick_contact") {
        openQuickContactModal("share");
        return;
    }
    if (action.kind === "connect_starter_sync") {
        if (options?.onConnectStarterSync) {
            options.onConnectStarterSync();
        } else {
            navigate({ view: "settings", initialSection: "sync" });
        }
        return;
    }
    navigate(action.target);
}

export interface SetupChecklistStepRowProps {
    step: SetupChecklistStep;
    onSelect: (step: SetupChecklistStep) => void;
    testIdPrefix?: string;
    showDoneBadge?: boolean;
}

export const SetupChecklistStepRow: React.FC<SetupChecklistStepRowProps> = ({
    step,
    onSelect,
    testIdPrefix = "checklist-step",
    showDoneBadge = false,
}) => {
    const { t } = useTranslation();
    const Icon = SETUP_STEP_ICONS[step.id];

    return (
        <button
            type="button"
            onClick={() => onSelect(step)}
            onKeyDown={(e) => {
                if (!e.repeat && (e.key === "Enter" || e.key === " ")) {
                    e.preventDefault();
                    onSelect(step);
                }
            }}
            data-testid={`${testIdPrefix}-${step.id}`}
            className={`w-full p-3 rounded-xl border transition-all duration-150 flex items-center justify-between gap-3 text-left cursor-pointer group ${
                step.done
                    ? "bg-emerald-50/50 border-emerald-200/60 opacity-85 hover:opacity-100"
                    : "bg-white/80 border-theme-subtle/60 hover:border-theme-primary hover:shadow-xs"
            }`}
        >
            <div className="flex items-start gap-3 min-w-0">
                <div className="shrink-0 mt-0.5">
                    {step.done ? (
                        <CheckCircle2 size={18} className="text-emerald-500" />
                    ) : (
                        <Circle
                            size={18}
                            className="text-theme-placeholder group-hover:text-theme-primary transition-colors"
                        />
                    )}
                </div>
                <div className="min-w-0 flex-1">
                    <div className="flex items-start gap-1.5">
                        <Icon size={14} className="text-theme-light shrink-0 mt-0.5" />
                        <div className="flex flex-wrap items-center gap-x-2 gap-y-1 min-w-0 flex-1">
                            <p
                                className={`text-xs font-bold leading-snug ${
                                    step.done
                                        ? "text-emerald-800"
                                        : "text-theme-primary"
                                }`}
                            >
                                {t(step.titleKey)}
                            </p>
                            {showDoneBadge && step.done && (
                                <span className="text-[10px] font-semibold px-1.5 py-0.5 rounded-full bg-emerald-100 text-emerald-700 shrink-0">
                                    {t("dashboard.setupChecklist.doneBadge", "Erledigt")}
                                </span>
                            )}
                        </div>
                    </div>
                    <p className="text-[11px] text-theme-light leading-snug mt-0.5">
                        {t(step.descKey)}
                    </p>
                    {step.hintKey && (
                        <p className="text-[11px] font-medium text-amber-700 leading-snug mt-1">
                            {t(step.hintKey, step.hintParams)}
                        </p>
                    )}
                </div>
            </div>
            <div className="shrink-0 text-theme-placeholder group-hover:text-theme-primary transition-colors">
                <ArrowRight size={14} />
            </div>
        </button>
    );
};

export interface FirstStepsChecklistProps {
    hasBackup: boolean;
    hasContact: boolean;
    hasVoucher: boolean;
    hasSync: boolean;
    hasIdentityRecovery?: boolean;
    profile?: PublicProfile | null;
    hasRatedContact?: boolean;
    hasQuickPin?: boolean;
    contactsCount?: number;
    isLoading?: boolean;
    userId?: string;
    profileScope?: string;
    onDismiss?: () => void;
    onOpenFullChecklist?: () => void;
    onConnectStarterSync?: () => void;
    isStarterSyncOnly?: boolean;
    starterBackupTtlDays?: number | null;
}

const FIRST_STEPS_DISMISSED_PREFIX = "humoco_first_steps_dismissed_";
const START_TOUR_DISMISSED_PREFIX = "humoco_start_tour_dismissed_";
const SECURITY_TOUR_DISMISSED_PREFIX = "humoco_security_tour_dismissed_";

export function clearFirstStepsDismissed(scope?: string | null): void {
    if (!scope) return;
    try {
        localStorage.removeItem(`${FIRST_STEPS_DISMISSED_PREFIX}${scope}`);
        localStorage.removeItem(`${START_TOUR_DISMISSED_PREFIX}${scope}`);
        localStorage.removeItem(`${SECURITY_TOUR_DISMISSED_PREFIX}${scope}`);
    } catch {
        // ignore best-effort storage
    }
}

export const FirstStepsChecklist: React.FC<FirstStepsChecklistProps> = ({
    hasBackup,
    hasContact,
    hasVoucher,
    hasSync,
    hasIdentityRecovery,
    profile,
    hasRatedContact,
    hasQuickPin = false,
    contactsCount,
    isLoading = false,
    userId,
    profileScope,
    onDismiss,
    onOpenFullChecklist,
    onConnectStarterSync,
    isStarterSyncOnly = false,
    starterBackupTtlDays = null,
}) => {
    const { t } = useTranslation();
    const { navigate } = useNavigation();

    const scope = userId || profileScope;
    const offlineScope = profileScope || userId;
    const startDismissKey = scope
        ? `${START_TOUR_DISMISSED_PREFIX}${scope}`
        : "humoco_start_tour_dismissed";
    const securityDismissKey = scope
        ? `${SECURITY_TOUR_DISMISSED_PREFIX}${scope}`
        : "humoco_security_tour_dismissed";

    const [isStartDismissed, setIsStartDismissed] = useState<boolean>(() => {
        try {
            return localStorage.getItem(startDismissKey) === "true";
        } catch {
            return false;
        }
    });

    const [isSecurityDismissed, setIsSecurityDismissed] = useState<boolean>(() => {
        try {
            return localStorage.getItem(securityDismissKey) === "true";
        } catch {
            return false;
        }
    });

    const [offlineModeChosen, setOfflineModeChosen] = useState<boolean>(() =>
        isOfflineStartChosen(offlineScope),
    );
    const [showSkipSyncWarning, setShowSkipSyncWarning] = useState(false);
    const [dismissConfirmPhase, setDismissConfirmPhase] = useState<'start' | 'security' | null>(null);

    useEffect(() => {
        try {
            setIsStartDismissed(localStorage.getItem(startDismissKey) === "true");
            setIsSecurityDismissed(localStorage.getItem(securityDismissKey) === "true");
        } catch {
            setIsStartDismissed(false);
            setIsSecurityDismissed(false);
        }
    }, [startDismissKey, securityDismissKey]);

    useEffect(() => {
        setOfflineModeChosen(isOfflineStartChosen(offlineScope));
    }, [offlineScope]);

    if (isLoading) {
        return null;
    }

    const resolvedContactsCount = contactsCount ?? (hasContact ? 1 : 0);
    const resolvedHasRatedContact = hasRatedContact ?? hasContact;

    const evaluation = evaluateSetupChecklist({
        profile,
        hasBackup,
        hasIdentityRecovery: Boolean(hasIdentityRecovery),
        hasQuickPin,
        contactsCount: resolvedContactsCount,
        hasRatedContact: resolvedHasRatedContact,
        hasVoucher,
        syncConnectedCount: hasSync ? 1 : 0,
        offlineModeChosen,
        isStarterSyncOnly,
        starterBackupTtlDays,
    });

    const showPhase1 = !evaluation.startDone && !isStartDismissed && evaluation.nextStartStep !== null;
    const showPhase2 = !showPhase1 && hasVoucher && !evaluation.securityCoreDone && !isSecurityDismissed;

    if (!showPhase1 && !showPhase2) {
        return null;
    }

    const handleDismissPhase = (phase: 'start' | 'security') => {
        if (phase === 'start') {
            setIsStartDismissed(true);
            try {
                localStorage.setItem(startDismissKey, "true");
            } catch {
                // ignore best-effort storage
            }
        } else {
            setIsSecurityDismissed(true);
            try {
                localStorage.setItem(securityDismissKey, "true");
            } catch {
                // ignore best-effort storage
            }
        }
        onDismiss?.();
    };

    const handleSkipSyncOffline = () => {
        setOfflineStartChosen(offlineScope, true);
        setOfflineModeChosen(true);
    };

    const handleOpenAll = () => {
        if (onOpenFullChecklist) {
            onOpenFullChecklist();
            return;
        }
        openSetupChecklist();
    };

    const securityCoreSteps = evaluation.securitySteps.filter(
        (step) => step.tier === "core" && !step.done,
    );
    const securityCoreDoneCount = evaluation.securitySteps.filter(
        (step) => step.tier === "core" && step.done,
    ).length;
    const securityCoreTotalCount = evaluation.securitySteps.filter(
        (step) => step.tier === "core",
    ).length;

    const activeCompleted = showPhase1
        ? evaluation.startCompletedCount
        : securityCoreDoneCount;
    const activeTotal = showPhase1
        ? evaluation.startTotalCount
        : securityCoreTotalCount;
    const progressPercent = Math.round(
        (activeCompleted / Math.max(activeTotal, 1)) * 100,
    );

    const activeStep = showPhase1 ? evaluation.nextStartStep : null;

    return (
        <div
            data-testid="first-steps-checklist"
            data-phase={showPhase1 ? "start" : "security"}
        >
            <Card
                variant="default"
                className="p-4 sm:p-5 border border-theme-subtle/60 bg-gradient-to-br from-white/90 to-theme-subtle/10 shadow-sm"
            >
                <div className="flex items-start sm:items-center justify-between gap-2 pb-3 border-b border-theme-subtle/40 mb-3">
                    <div className="flex flex-wrap items-center gap-x-2 gap-y-1.5 min-w-0 flex-1">
                        <h3 className="text-sm font-bold text-theme-primary">
                            {showPhase1
                                ? t("dashboard.setupChecklist.phaseStartTitle", "Schnellstart")
                                : t("dashboard.setupChecklist.phaseSecurityTitle", "Werte absichern")}
                        </h3>
                        <span className="text-[11px] font-semibold text-theme-light bg-theme-subtle/30 px-2 py-0.5 rounded-full whitespace-nowrap shrink-0">
                            {t("dashboard.stepsProgress", {
                                completed: activeCompleted,
                                total: activeTotal,
                            })}
                        </span>
                        <button
                            type="button"
                            onClick={handleOpenAll}
                            data-testid="open-full-checklist-button"
                            className="sm:ml-auto inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg text-xs font-semibold text-theme-primary hover:bg-theme-primary/10 transition-colors cursor-pointer shrink-0"
                        >
                            <ListChecks size={14} className="shrink-0" />
                            <span>{t("dashboard.setupChecklist.showAllBtn", "Alle Schritte")}</span>
                        </button>
                    </div>
                    <button
                        type="button"
                        onClick={() => setDismissConfirmPhase(showPhase1 ? 'start' : 'security')}
                        aria-label={t("dashboard.dismissChecklist")}
                        title={t("dashboard.dismissChecklist")}
                        className="shrink-0 p-1 rounded-lg text-theme-light hover:text-theme-secondary hover:bg-bg-app transition-colors cursor-pointer"
                        data-testid="dismiss-checklist-button"
                    >
                        <X size={16} />
                    </button>
                </div>

                <div className="w-full h-1.5 rounded-full bg-theme-subtle/30 overflow-hidden mb-3">
                    <div
                        className="h-full rounded-full bg-theme-primary transition-all duration-300"
                        style={{ width: `${progressPercent}%` }}
                    />
                </div>

                {showPhase1 && activeStep ? (
                    <div className="space-y-2.5">
                        {activeStep.id === "sync" ? (
                            <>
                                <div className="rounded-xl border border-theme-primary/25 bg-theme-primary/[0.03] p-3.5 flex flex-col lg:flex-row lg:items-center justify-between gap-3">
                                    <div className="flex items-start gap-2.5 min-w-0 flex-1">
                                        <Cloud
                                            size={18}
                                            className="text-theme-primary shrink-0 mt-0.5"
                                        />
                                        <p className="text-xs text-theme-secondary leading-relaxed">
                                            {t(activeStep.descKey)}
                                        </p>
                                    </div>
                                    <Button
                                        type="button"
                                        variant="primary"
                                        size="sm"
                                        onClick={() =>
                                            executeSetupChecklistAction(activeStep.action, navigate, {
                                                onConnectStarterSync,
                                            })
                                        }
                                        data-testid="checklist-step-sync"
                                        className="w-full lg:w-auto gap-1.5 shadow-sm leading-tight text-center lg:whitespace-nowrap cursor-pointer"
                                    >
                                        <span>{t(activeStep.titleKey)}</span>
                                        <ArrowRight size={15} className="shrink-0" />
                                    </Button>
                                </div>
                                <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 px-1">
                                    <p className="min-w-0 flex-1 basis-56 text-[11px] text-theme-light leading-snug">
                                        {t(
                                            "dashboard.setupChecklist.offlineStartHint",
                                            "Für Treffen vor Ort kannst du auch sofort ohne Postfach per QR-Code starten.",
                                        )}
                                    </p>
                                    <button
                                        type="button"
                                        onClick={() => setShowSkipSyncWarning(true)}
                                        data-testid="checklist-skip-sync-offline-btn"
                                        className="text-[11px] font-medium text-theme-light hover:text-theme-secondary underline underline-offset-2 py-1.5 px-1 rounded focus:outline-none focus-visible:ring-2 focus-visible:ring-theme-primary/50 transition-colors cursor-pointer shrink-0"
                                    >
                                        {t(
                                            "dashboard.setupChecklist.skipSyncOfflineBtn",
                                            "Erstmal ohne Postfach",
                                        )}
                                    </button>
                                </div>
                            </>
                        ) : (
                            <SetupChecklistStepRow
                                step={activeStep}
                                onSelect={(s) =>
                                    executeSetupChecklistAction(s.action, navigate, {
                                        onConnectStarterSync,
                                    })
                                }
                            />
                        )}
                    </div>
                ) : (
                    <div className="space-y-2.5">
                        <p className="text-xs text-theme-secondary leading-relaxed">
                            {t(
                                "dashboard.setupChecklist.phaseSecurityIntro",
                                "Du hast deinen ersten Gutschein – sichere dein Profil kurz gegen Handyverlust ab.",
                            )}
                        </p>
                        <div className="grid grid-cols-1 lg:grid-cols-2 gap-2.5">
                            {securityCoreSteps.map((step) => (
                                <SetupChecklistStepRow
                                    key={step.id}
                                    step={step}
                                    onSelect={(s) =>
                                        executeSetupChecklistAction(s.action, navigate, {
                                            onConnectStarterSync,
                                        })
                                    }
                                />
                            ))}
                        </div>
                    </div>
                )}
            </Card>

            <ConfirmationModal
                isOpen={dismissConfirmPhase !== null}
                title={
                    dismissConfirmPhase === 'start'
                        ? t(
                              "dashboard.setupChecklist.dismissPhase1ConfirmTitle",
                              "Schnellstart dauerhaft ausblenden?",
                          )
                        : t(
                              "dashboard.setupChecklist.dismissPhase2ConfirmTitle",
                              "Sicherheits-Hinweise dauerhaft ausblenden?",
                          )
                }
                description={
                    dismissConfirmPhase === 'start'
                        ? t(
                              "dashboard.setupChecklist.dismissPhase1ConfirmDesc",
                              "Diese Schnellstart-Punkte helfen dir bei den wichtigsten Grundlagen beim Einrichten. Wirklich für immer ausblenden?",
                          )
                        : t(
                              "dashboard.setupChecklist.dismissPhase2ConfirmDesc",
                              "Diese Schritte helfen dir, dein Profil und deine Gutscheine gegen Verlust abzusichern. Wirklich für immer ausblenden?",
                          )
                }
                cancelText={t("common.cancel", "Abbrechen")}
                confirmText={t(
                    "dashboard.setupChecklist.dismissConfirmBtn",
                    "Dauerhaft ausblenden",
                )}
                confirmVariant="primary"
                onCancel={() => setDismissConfirmPhase(null)}
                onConfirm={() => {
                    const phase = dismissConfirmPhase;
                    setDismissConfirmPhase(null);
                    if (phase) {
                        handleDismissPhase(phase);
                    }
                }}
            />

            <ModalShell
                isOpen={showSkipSyncWarning && activeStep?.id === "sync"}
                onClose={() => setShowSkipSyncWarning(false)}
                closeOnBackdrop={false}
                maxWidth="md"
                title={
                    <h2 className="text-xl font-bold text-theme-primary mb-2">
                        {t(
                            "dashboard.setupChecklist.skipSyncConfirmTitle",
                            "Wirklich ohne Online-Postfach starten?",
                        )}
                    </h2>
                }
                description={
                    <p className="text-sm text-theme-secondary leading-relaxed">
                        {t(
                            "dashboard.setupChecklist.skipSyncConfirmDesc",
                            "Das Online-Postfach ist die wichtigste Funktion der App: Es sichert dein Profil automatisch, schützt vor Doppelausgaben und lässt dich Zahlungen sowie Bürgschafts-Anfragen direkt empfangen. Wir empfehlen dringend, es sofort einzurichten.",
                        )}
                    </p>
                }
                footer={
                    <div className="flex flex-col items-center gap-2">
                        <Button
                            type="button"
                            variant="primary"
                            autoFocus
                            data-testid="skip-sync-confirm-setup-btn"
                            onClick={() => {
                                setShowSkipSyncWarning(false);
                                if (activeStep) {
                                    executeSetupChecklistAction(activeStep.action, navigate, {
                                        onConnectStarterSync,
                                    });
                                }
                            }}
                            className="w-full cursor-pointer"
                        >
                            {t(
                                "dashboard.setupChecklist.skipSyncConfirmSetupBtn",
                                "Postfach jetzt einrichten",
                            )}
                        </Button>
                        <button
                            type="button"
                            data-testid="skip-sync-confirm-continue-btn"
                            onClick={() => {
                                setShowSkipSyncWarning(false);
                                handleSkipSyncOffline();
                            }}
                            className="text-xs font-medium text-theme-light hover:text-theme-secondary underline underline-offset-2 py-1.5 px-2 rounded focus:outline-none focus-visible:ring-2 focus-visible:ring-theme-primary/50 transition-colors cursor-pointer"
                        >
                            {t(
                                "dashboard.setupChecklist.skipSyncConfirmContinueBtn",
                                "Trotzdem ohne Postfach",
                            )}
                        </button>
                    </div>
                }
            />
        </div>
    );
};

export default FirstStepsChecklist;
