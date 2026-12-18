// src/components/ui/Card.tsx
import React from 'react';

export interface CardProps extends React.HTMLAttributes<HTMLDivElement> {
    children: React.ReactNode;
    className?: string;
    header?: React.ReactNode;
    variant?: 'default' | 'glass' | 'accent' | 'none' | 'danger' | 'warning';
    padding?: 'none' | 'sm' | 'md' | 'lg';
    hover?: boolean;
    onClick?: () => void;
}

const paddingStyles = {
    none: '',
    sm: 'p-3.5 sm:p-4',
    md: 'p-4 sm:p-5',
    lg: 'p-5 sm:p-6',
};

export function Card({ 
    children, 
    className = "", 
    header,
    variant = 'default', 
    padding,
    hover = false,
    onClick,
    ...rest
}: CardProps) {
    const baseStyles = "rounded-3xl transition-all duration-300 overflow-hidden";
    
    const variantStyles = {
        default: "bg-white shadow-premium border border-theme-subtle/50",
        glass: "bg-white/70 backdrop-blur-md shadow-premium border border-white/40",
        accent: "bg-surface-accent shadow-premium border border-theme-accent/20",
        danger: "bg-rose-50/50 backdrop-blur-md shadow-premium border border-rose-200/50",
        warning: "bg-amber-50/50 backdrop-blur-md shadow-premium border border-amber-200/50",
        none: ""
    };

    const hoverStyles = hover 
        ? "hover:shadow-premium-hover hover:-translate-y-0.5 active:scale-[0.99] cursor-pointer" 
        : "";

    const hasCustomBasePadding = /(?:^|\s)!?p(?:[xytrbl])?-(?:\d|\[)/.test(className);
    const resolvedPaddingClass = !header
        ? padding !== undefined
            ? paddingStyles[padding]
            : !hasCustomBasePadding
                ? paddingStyles.md
                : ""
        : "";
    const headerBodyPaddingClass = padding !== undefined ? paddingStyles[padding] : "p-4 sm:p-6";

    return (
        <div 
            className={`${baseStyles} ${variantStyles[variant]} ${hoverStyles} ${resolvedPaddingClass} ${className}`}
            onClick={onClick}
            {...rest}
        >
            {header && (
                <div className={`px-4 py-3 sm:px-6 sm:py-4 border-b transition-colors ${
                    variant === 'danger' ? 'border-rose-200/50 bg-rose-100/30' : 
                    variant === 'warning' ? 'border-amber-200/50 bg-amber-100/30' : 
                    'border-theme-subtle/40 bg-slate-50/50'
                }`}>
                    {header}
                </div>
            )}
            {header ? (
                <div className={headerBodyPaddingClass}>
                    {children}
                </div>
            ) : (
                children
            )}
        </div>
    );
}
