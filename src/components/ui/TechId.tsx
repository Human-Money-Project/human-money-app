// src/components/ui/TechId.tsx
import React, { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Check, Copy, Hash } from 'lucide-react';
import { UserAvatar } from './UserAvatar';
import { useUiMode } from '../../context/UiModeContext';
import { copyToClipboard } from '../../utils/clipboard';
import { formatShortDid } from '../../utils/userIdHelper';

export type TechIdKind = 'did' | 'bundle' | 'proof' | 'device' | 'voucher' | 'hash';

export interface TechIdProps {
    value: string;
    kind?: TechIdKind;
    label?: string;
    copyable?: boolean;
    compact?: boolean;
    full?: boolean;
    showAvatar?: boolean;
    className?: string;
}

const DID_TAIL_LENGTH = 4;
const DID_PREFIX = 'did:';
const DID_MAX_MIDDLE_CHARS = 12;

export function formatShortFingerprint(value: string, kind?: TechIdKind): string {
    const trimmed = value.trim();
    if (kind === 'did' || trimmed.startsWith(DID_PREFIX)) {
        return formatShortDid(trimmed);
    }
    if (trimmed.length <= 8) return trimmed;
    return `…${trimmed.slice(-6)}`;
}

export function formatMiddleTruncatedId(value: string, headLen = 12, tailLen = DID_TAIL_LENGTH): string {
    const trimmed = value.trim();
    if (trimmed.length <= headLen + tailLen + 1) return trimmed;
    return `${trimmed.slice(0, headLen)}…${trimmed.slice(-tailLen)}`;
}

interface DynamicDidParts {
    prefix: string;
    middle: string;
    tail: string;
    truncated: boolean;
}

function splitDidForDynamicDisplay(value: string): DynamicDidParts | null {
    const trimmed = value.trim();
    if (!trimmed.startsWith(DID_PREFIX)) return null;
    if (trimmed.length <= DID_PREFIX.length + DID_TAIL_LENGTH + 1) return null;

    const tail = trimmed.slice(-DID_TAIL_LENGTH);
    const rawMiddle = trimmed.slice(DID_PREFIX.length, -DID_TAIL_LENGTH);
    if (rawMiddle.length > DID_MAX_MIDDLE_CHARS) {
        return {
            prefix: DID_PREFIX,
            middle: rawMiddle.slice(0, DID_MAX_MIDDLE_CHARS),
            tail,
            truncated: true,
        };
    }
    return {
        prefix: DID_PREFIX,
        middle: rawMiddle,
        tail,
        truncated: false,
    };
}

/**
 * Displays technical identifiers safely per UI mode:
 * - Simple mode: compact Identicon (or #) + short fingerprint (`did:…xxxx` for DIDs, no raw `did:key:` leak in DOM) + copy button.
 * - Expert mode:
 *   - DIDs default to a single-line dynamic form that grows with available width (`did:…xxxx` up to `did:key:z6Mk…xxxx`) with full tooltip.
 *   - Full raw DID is only shown when `full` is explicitly set (Settings → Profile).
 *   - Non-DID technical IDs (`bundle`, `proof`, `device`, `voucher`, `hash`) keep full monospace display in Expert mode.
 */
export const TechId: React.FC<TechIdProps> = ({
    value,
    kind = 'did',
    label,
    copyable = true,
    compact = false,
    full = false,
    showAvatar,
    className = '',
}) => {
    const { t } = useTranslation();
    const { isExpert } = useUiMode();
    const [copied, setCopied] = useState(false);
    const timeoutRef = useRef<number | null>(null);

    useEffect(() => {
        return () => {
            if (timeoutRef.current !== null) {
                window.clearTimeout(timeoutRef.current);
            }
        };
    }, []);

    if (!value) return null;

    const handleCopy = async (e: React.MouseEvent) => {
        e.stopPropagation();
        const ok = await copyToClipboard(value);
        if (ok) {
            setCopied(true);
            if (timeoutRef.current !== null) {
                window.clearTimeout(timeoutRef.current);
            }
            timeoutRef.current = window.setTimeout(() => setCopied(false), 1800);
        }
    };

    const isDid = kind === 'did' || value.trim().startsWith(DID_PREFIX);
    const renderAvatar = showAvatar ?? isDid;
    const renderLeadingHash = !isDid && showAvatar !== false;
    const shortFingerprint = formatShortFingerprint(value, kind);
    const dynamicDid = isExpert && isDid && !full ? splitDidForDynamicDisplay(value) : null;
    const showFullValue = isExpert && (!isDid || full || !dynamicDid);

    return (
        <span
            className={`inline-flex items-center max-w-full min-w-0 overflow-hidden border border-theme-subtle/70 bg-bg-app/70 text-theme-secondary ${
                compact
                    ? 'gap-1 rounded-md px-1.5 py-0 text-[10px]'
                    : 'gap-1.5 rounded-lg px-2 py-0.5 text-xs'
            } ${className}`}
            data-testid="tech-id"
            data-mode={isExpert ? 'expert' : 'simple'}
        >
            {renderAvatar ? (
                <span className="shrink-0 inline-flex items-center" aria-hidden="true">
                    <UserAvatar size={compact ? 14 : 18} />
                </span>
            ) : renderLeadingHash ? (
                <Hash size={compact ? 10 : 12} className="shrink-0 text-theme-light" aria-hidden="true" />
            ) : null}

            {label && (
                <span className={`${compact ? 'text-[9px]' : 'text-[11px]'} font-medium text-theme-light shrink-0`}>
                    {label}:
                </span>
            )}

            {dynamicDid ? (
                <code
                    title={value}
                    onClick={copyable ? handleCopy : undefined}
                    className={`inline-flex items-center min-w-0 font-mono text-theme-secondary whitespace-nowrap overflow-hidden ${
                        copyable ? 'cursor-pointer hover:text-theme-primary' : ''
                    } ${compact ? 'text-[9px] leading-tight' : 'text-[11px]'}`}
                    data-testid="tech-id-value"
                >
                    <span className="shrink-0">{dynamicDid.prefix}</span>
                    <span className="min-w-0 overflow-hidden whitespace-nowrap">{dynamicDid.middle}</span>
                    <span className="shrink-0">
                        {dynamicDid.truncated ? '…' : ''}
                        {dynamicDid.tail}
                    </span>
                </code>
            ) : showFullValue ? (
                <code
                    className={`font-mono text-theme-secondary break-all select-all ${
                        compact ? 'text-[9px] leading-tight' : 'text-[11px]'
                    }`}
                    data-testid="tech-id-value"
                >
                    {value}
                </code>
            ) : (
                <span
                    className={`font-mono font-semibold text-theme-secondary whitespace-nowrap shrink-0 ${
                        compact ? 'text-[9px] leading-tight' : 'text-[11px]'
                    }`}
                    data-testid="tech-id-value"
                >
                    {shortFingerprint}
                </span>
            )}

            {copyable && (
                <button
                    type="button"
                    onClick={handleCopy}
                    className="shrink-0 p-0.5 rounded text-theme-light hover:text-theme-primary transition-colors cursor-pointer"
                    aria-label={copied ? t('common.copied') : t('common.copyId')}
                    title={copied ? t('common.copied') : t('common.copyId')}
                    data-testid="tech-id-copy"
                >
                    {copied ? (
                        <Check size={compact ? 10 : 12} className="text-theme-success" />
                    ) : (
                        <Copy size={compact ? 10 : 12} />
                    )}
                </button>
            )}
        </span>
    );
};
