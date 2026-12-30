import React, { useContext, useEffect, useId, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { MoreHorizontal, RefreshCw } from 'lucide-react';
import { BackButton } from './BackButton';

export const ShellTitleContext = React.createContext<string | null>(null);

export interface PageHeaderProps {
    title?: string | React.ReactNode;
    description?: string | React.ReactNode;
    onBack?: () => void;
    actions?: React.ReactNode;
    menuActions?: React.ReactNode;
    menuBusy?: boolean;
    menuActive?: boolean;
    className?: string;
}

export function PageHeader({
    title,
    description,
    onBack,
    actions,
    menuActions,
    menuBusy = false,
    menuActive = false,
    className = '',
}: PageHeaderProps) {
    const { t } = useTranslation();
    const shellTitle = useContext(ShellTitleContext);
    const [isMoreOpen, setIsMoreOpen] = useState(false);
    const menuId = useId();
    const menuRef = useRef<HTMLDivElement | null>(null);
    const moreButtonRef = useRef<HTMLButtonElement | null>(null);

    useEffect(() => {
        if (!isMoreOpen) return;

        const handleOutsideInteraction = (event: Event) => {
            const target = event.target as Node | null;
            if (target && menuRef.current && !menuRef.current.contains(target)) {
                setIsMoreOpen(false);
            }
        };

        const handleKeyDown = (event: KeyboardEvent) => {
            if (event.key === 'Escape') {
                setIsMoreOpen(false);
                moreButtonRef.current?.focus();
            }
        };

        document.addEventListener('pointerdown', handleOutsideInteraction);
        document.addEventListener('mousedown', handleOutsideInteraction);
        document.addEventListener('focusin', handleOutsideInteraction);
        document.addEventListener('keydown', handleKeyDown);
        return () => {
            document.removeEventListener('pointerdown', handleOutsideInteraction);
            document.removeEventListener('mousedown', handleOutsideInteraction);
            document.removeEventListener('focusin', handleOutsideInteraction);
            document.removeEventListener('keydown', handleKeyDown);
        };
    }, [isMoreOpen]);

    const handleMenuClick = (event: React.MouseEvent<HTMLDivElement>) => {
        const target = event.target instanceof Element ? event.target : null;
        const button = target?.closest('button');
        if (button && !button.disabled) {
            setIsMoreOpen(false);
        }
    };

    const isDuplicateShellTitle =
        Boolean(shellTitle) &&
        typeof title === 'string' &&
        title.trim() === shellTitle!.trim();
    const effectiveTitle = isDuplicateShellTitle ? undefined : title;

    if (!effectiveTitle && !description && !onBack && !actions && !menuActions) {
        return null;
    }

    const isCompactBar = !effectiveTitle && !description;

    return (
        <header className={`@container flex-shrink-0 px-4 sm:px-6 ${isCompactBar ? 'py-1.5 mb-1.5' : 'py-2 mb-2'} border-b border-theme-subtle/50 ${className}`.trim()}>
            <div className={`flex items-center justify-between ${isCompactBar ? 'flex-nowrap gap-2' : 'flex-wrap gap-x-4 gap-y-2.5'}`}>
                <div
                    className={`flex items-center gap-3 ${
                        effectiveTitle || description
                            ? 'min-w-[min(100%,14rem)] flex-[1_1_14rem]'
                            : 'shrink-0'
                    }`}
                >
                    {onBack && <BackButton onClick={onBack} />}
                    {(effectiveTitle || description) && (
                        <div className="flex flex-col min-w-0">
                            {effectiveTitle && (typeof effectiveTitle === 'string' ? (
                                <h1 className="text-xl sm:text-2xl font-black text-theme-primary tracking-tight leading-tight break-normal">{effectiveTitle}</h1>
                            ) : (
                                effectiveTitle
                            ))}
                            {description && (
                                typeof description === 'string' ? (
                                    <p className="text-[11px] sm:text-xs font-medium text-theme-light uppercase tracking-wider opacity-75 mt-0.5 leading-snug">{description}</p>
                                ) : (
                                    <div className="text-[11px] sm:text-xs font-medium text-theme-light mt-0.5 leading-snug">{description}</div>
                                )
                            )}
                        </div>
                    )}
                </div>
                {(actions || menuActions) && (
                    <div
                        className={`flex items-center justify-end max-w-full ml-auto ${isCompactBar ? 'flex-nowrap gap-1.5 sm:gap-2 min-w-0' : 'flex-wrap gap-2'}`}
                        onClickCapture={(event) => {
                            if (
                                isMoreOpen &&
                                menuRef.current &&
                                !menuRef.current.contains(event.target as Node)
                            ) {
                                setIsMoreOpen(false);
                            }
                        }}
                    >
                        {actions}
                        {menuActions && (
                            <div className="relative" ref={menuRef}>
                                <button
                                    ref={moreButtonRef}
                                    type="button"
                                    onClick={() => setIsMoreOpen((prev) => !prev)}
                                    aria-label={t('common.moreActions')}
                                    aria-expanded={isMoreOpen}
                                    aria-controls={menuId}
                                    aria-busy={menuBusy || undefined}
                                    data-active={menuActive ? 'true' : undefined}
                                    data-testid="page-header-more-actions"
                                    className={`inline-flex items-center justify-center min-h-[38px] min-w-[38px] p-2 rounded-xl border transition-colors cursor-pointer ${
                                        menuActive || isMoreOpen
                                            ? 'border-theme-primary/50 bg-theme-primary/5 text-theme-primary'
                                            : 'border-theme-subtle bg-white text-theme-secondary hover:border-theme-primary/40 hover:text-theme-primary'
                                    }`}
                                >
                                    {menuBusy ? (
                                        <RefreshCw size={17} className="animate-spin text-theme-primary" />
                                    ) : (
                                        <MoreHorizontal size={18} />
                                    )}
                                </button>
                                {isMoreOpen && (
                                    <div
                                        id={menuId}
                                        data-testid="page-header-more-menu"
                                        onClick={handleMenuClick}
                                        className="absolute right-0 mt-2 w-max min-w-[14rem] max-w-[min(20rem,calc(100vw-2rem))] z-40 rounded-2xl border border-theme-subtle bg-white shadow-xl p-2 flex flex-col gap-1.5 [&_button]:w-full [&_button]:justify-start [&_button]:text-left"
                                    >
                                        {menuActions}
                                    </div>
                                )}
                            </div>
                        )}
                    </div>
                )}
            </div>
        </header>
    );
}

export default PageHeader;
