// src/components/wallet/dashboard/DashboardActionsGrid.tsx
import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Plus, ArrowUpRight, ArrowDownLeft, X } from 'lucide-react';
import { Button } from '../../ui/Button';
import type { useNavigation } from '../../../context/NavigationContext';
import type { AggregatedBalance } from '../../../types';

type NavigateFn = ReturnType<typeof useNavigation>['navigate'];

const WELCOME_DISMISSED_PREFIX = 'humoco_welcome_dismissed_';

interface DashboardActionsGridProps {
    balances: AggregatedBalance[];
    feedbackMsg: string;
    onProtectedNavigate: (target: Parameters<NavigateFn>[0]) => void;
    onNavigate: NavigateFn;
    showWelcome?: boolean;
    welcomeScope?: string;
}

export function DashboardActionsGrid({
    balances,
    feedbackMsg,
    onProtectedNavigate,
    onNavigate,
    showWelcome,
    welcomeScope,
}: DashboardActionsGridProps) {
    const { t } = useTranslation();
    const storageKey = welcomeScope
        ? `${WELCOME_DISMISSED_PREFIX}${welcomeScope}`
        : 'humoco_welcome_dismissed';

    const [isWelcomeDismissed, setIsWelcomeDismissed] = useState<boolean>(() => {
        try {
            return localStorage.getItem(storageKey) === 'true';
        } catch {
            return false;
        }
    });

    useEffect(() => {
        try {
            setIsWelcomeDismissed(localStorage.getItem(storageKey) === 'true');
        } catch {
            setIsWelcomeDismissed(false);
        }
    }, [storageKey]);

    const handleDismissWelcome = () => {
        setIsWelcomeDismissed(true);
        try {
            localStorage.setItem(storageKey, 'true');
        } catch {
            // ignore best-effort storage
        }
    };

    const shouldShowWelcome =
        (showWelcome !== undefined ? showWelcome : balances.length === 0) &&
        !isWelcomeDismissed;

    return (
        <>
            <div
                className="flex flex-wrap items-center justify-center md:justify-start gap-2 sm:gap-2.5 mb-4"
                data-testid="dashboard-primary-actions"
            >
                <Button
                    onClick={() => onProtectedNavigate({ view: 'send_vouchers' })}
                    className="flex-1 min-w-fit lg:flex-initial lg:min-w-[140px] px-2.5 sm:px-3.5 text-xs sm:text-sm lg:text-base gap-1 sm:gap-2 shadow-sm whitespace-nowrap"
                    size="md"
                    data-testid="dashboard-action-send"
                >
                    <ArrowUpRight size={16} className="shrink-0" />
                    <span>{t('transfer.send')}</span>
                </Button>
                <Button
                    onClick={() => onNavigate({ view: 'receive_bundle' })}
                    className="flex-1 min-w-fit lg:flex-initial lg:min-w-[140px] px-2.5 sm:px-3.5 text-xs sm:text-sm lg:text-base gap-1 sm:gap-2 shadow-sm whitespace-nowrap"
                    variant="secondary"
                    size="md"
                    data-testid="dashboard-action-receive"
                >
                    <ArrowDownLeft size={16} className="shrink-0" />
                    <span>{t('transfer.receive')}</span>
                </Button>
                <Button
                    onClick={() =>
                        onProtectedNavigate({
                            view: 'create_voucher',
                            previousView: { view: 'logged_in' },
                        })
                    }
                    className="flex-1 min-w-[115px] lg:flex-initial lg:min-w-[140px] px-2.5 sm:px-3.5 text-xs sm:text-sm lg:text-base gap-1 sm:gap-2 shadow-sm"
                    variant="secondary"
                    size="md"
                    data-testid="dashboard-action-create"
                >
                    <Plus size={16} className="shrink-0" />
                    <span className="truncate">{t('common.create')}</span>
                </Button>
            </div>

            {shouldShowWelcome && (
                <div
                    data-testid="dashboard-welcome-banner"
                    className="relative px-8 pt-2 text-center"
                >
                    <button
                        type="button"
                        onClick={handleDismissWelcome}
                        data-testid="dismiss-welcome-banner"
                        aria-label={t('common.close', 'Schließen')}
                        title={t('common.close', 'Schließen')}
                        className="absolute right-1 top-1 p-1.5 rounded-lg text-theme-light hover:text-theme-secondary hover:bg-bg-app transition-colors cursor-pointer"
                    >
                        <X size={16} />
                    </button>
                    <h1 className="text-2xl sm:text-3xl font-black text-theme-primary tracking-tighter">
                        {t('dashboard.welcomeTitle')}
                    </h1>
                    <p className="text-sm font-medium text-theme-light mt-1">
                        {t('dashboard.welcomeSubtitle')}
                    </p>
                </div>
            )}

            {feedbackMsg && <p className="text-center text-red-500 mb-4">{feedbackMsg}</p>}
        </>
    );
}
