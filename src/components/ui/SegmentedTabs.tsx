import React, { useLayoutEffect } from 'react';
import { useUiMode } from '../../context/UiModeContext';

export interface SegmentedTabItem<T extends string = string> {
    id: T;
    label: React.ReactNode;
    icon?: React.ReactNode;
    badge?: React.ReactNode;
    badgeTestId?: string;
    disabled?: boolean;
    testId?: string;
    advancedOnly?: boolean;
}

export interface SegmentedTabsProps<T extends string = string> {
    tabs: SegmentedTabItem<T>[];
    activeTab: T;
    onChange: (id: T) => void;
    fullWidth?: boolean;
    hideWhenSingle?: boolean;
    className?: string;
}

export function SegmentedTabs<T extends string = string>({
    tabs,
    activeTab,
    onChange,
    fullWidth = false,
    hideWhenSingle = false,
    className = '',
}: SegmentedTabsProps<T>) {
    const { isExpert } = useUiMode();
    const visibleTabs = tabs.filter((tab) => !tab.advancedOnly || isExpert);
    const isActiveVisible = visibleTabs.some((tab) => tab.id === activeTab);
    const fallbackTabId = visibleTabs.find((tab) => !tab.disabled)?.id ?? visibleTabs[0]?.id;
    const effectiveActiveTab = isActiveVisible ? activeTab : (fallbackTabId ?? activeTab);

    useLayoutEffect(() => {
        if (!isActiveVisible && fallbackTabId !== undefined && fallbackTabId !== activeTab) {
            onChange(fallbackTabId);
        }
    }, [isActiveVisible, fallbackTabId, activeTab, onChange]);

    if (hideWhenSingle && visibleTabs.length <= 1) {
        return null;
    }

    return (
        <div
            role="tablist"
            className={`p-1 sm:p-1.5 bg-white/50 backdrop-blur-md rounded-2xl border border-theme-subtle shadow-inner-soft gap-0.5 sm:gap-1 max-w-full ${
                fullWidth ? 'flex flex-wrap w-full' : 'inline-flex flex-nowrap overflow-x-auto'
            } ${className}`}
        >
            {visibleTabs.map((tab) => {
                const isActive = effectiveActiveTab === tab.id;
                const hasBadge = tab.badge !== undefined && tab.badge !== null && tab.badge !== false;
                return (
                    <button
                        key={tab.id}
                        type="button"
                        role="tab"
                        aria-selected={isActive}
                        disabled={tab.disabled}
                        data-testid={tab.testId}
                        onClick={() => onChange(tab.id)}
                        className={`${
                            fullWidth ? 'flex-1 min-w-fit' : 'shrink-0'
                        } flex items-center justify-center gap-1 sm:gap-1.5 px-2 sm:px-4 py-2 rounded-xl text-[11px] sm:text-xs font-bold uppercase tracking-tight sm:tracking-wider whitespace-nowrap transition-all cursor-pointer disabled:cursor-not-allowed disabled:opacity-50 ${
                            isActive
                                ? 'bg-white text-theme-primary shadow-sm'
                                : 'text-theme-light hover:text-theme-secondary hover:bg-white/40'
                        }`}
                    >
                        {tab.icon && <span className="shrink-0">{tab.icon}</span>}
                        <span>{tab.label}</span>
                        {hasBadge && (
                            <span
                                data-testid={tab.badgeTestId}
                                className={`px-1.5 py-0.5 rounded-full text-[10px] font-black tabular-nums ${
                                    isActive
                                        ? 'bg-theme-primary/10 text-theme-primary'
                                        : 'bg-theme-subtle/50 text-theme-light'
                                }`}
                            >
                                {tab.badge}
                            </span>
                        )}
                    </button>
                );
            })}
        </div>
    );
}
