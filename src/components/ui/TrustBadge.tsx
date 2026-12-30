import React, { useState, useRef, useEffect, useCallback } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { Shield, ShieldCheck, ShieldAlert, BadgeCheck, ArrowRight, ArrowUpRight } from 'lucide-react';
import { useOptionalNavigation } from '../../context/NavigationContext';
import { useUiMode } from '../../context/UiModeContext';
import { VoucherTrustDto } from '../../types';
import { classifyTrustVisual, openTrustTargetInAtlas } from '../../utils/trustPresentation';

export interface TrustBadgeProps {
  trust?: VoucherTrustDto | null;
  size?: 'sm' | 'md';
  className?: string;
  interactive?: boolean;
  compact?: boolean;
  voucherStatus?: string;
  subject?: 'voucher' | 'person';
}

export const TrustBadge: React.FC<TrustBadgeProps> = ({
  trust,
  size = 'md',
  className = '',
  interactive = true,
  compact = false,
  voucherStatus,
  subject = 'voucher',
}) => {
  const { t } = useTranslation();
  const { isExpert } = useUiMode();
  const navigation = useOptionalNavigation();
  const [showPopover, setShowPopover] = useState(false);
  const [coords, setCoords] = useState<{ top: number; left: number; isAbove: boolean }>({
    top: 0,
    left: 12,
    isAbove: false,
  });
  const badgeRef = useRef<HTMLSpanElement>(null);
  const popoverRef = useRef<HTMLDivElement>(null);
  const closeTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const updateCoords = useCallback(() => {
    if (badgeRef.current) {
      const rect = badgeRef.current.getBoundingClientRect();
      const innerHeight = typeof window !== 'undefined' ? window.innerHeight : 800;
      const spaceBelow = innerHeight - rect.bottom;
      const isAbove = spaceBelow < 220 && rect.top > spaceBelow;
      const innerWidth = typeof window !== 'undefined' ? window.innerWidth : 1024;
      const left = Math.max(12, Math.min(rect.left, innerWidth - 300));
      const top = isAbove ? rect.top - 8 : rect.bottom + 8;
      setCoords({ top, left, isAbove });
    }
  }, []);

  useEffect(() => {
    if (!showPopover) return;
    updateCoords();

    const clearCloseTimeout = () => {
      if (closeTimeoutRef.current) {
        clearTimeout(closeTimeoutRef.current);
        closeTimeoutRef.current = null;
      }
    };

    const handleScroll = () => {
      clearCloseTimeout();
      setShowPopover(false);
    };

    window.addEventListener('resize', updateCoords);
    window.addEventListener('scroll', handleScroll, true);

    const handleDocKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        clearCloseTimeout();
        setShowPopover(false);
        badgeRef.current?.focus();
      }
    };

    const handleDocPointerDown = (e: MouseEvent | TouchEvent) => {
      const target = e.target as Node | null;
      if (!target) return;
      if (badgeRef.current?.contains(target) || popoverRef.current?.contains(target)) {
        return;
      }
      clearCloseTimeout();
      setShowPopover(false);
    };

    document.addEventListener('keydown', handleDocKeyDown);
    document.addEventListener('mousedown', handleDocPointerDown);
    document.addEventListener('touchstart', handleDocPointerDown);

    return () => {
      window.removeEventListener('resize', updateCoords);
      window.removeEventListener('scroll', handleScroll, true);
      document.removeEventListener('keydown', handleDocKeyDown);
      document.removeEventListener('mousedown', handleDocPointerDown);
      document.removeEventListener('touchstart', handleDocPointerDown);
    };
  }, [showPopover, updateCoords]);

  useEffect(() => {
    return () => {
      if (closeTimeoutRef.current) {
        clearTimeout(closeTimeoutRef.current);
      }
    };
  }, []);

  const handleMouseEnter = () => {
    if (closeTimeoutRef.current) {
      clearTimeout(closeTimeoutRef.current);
      closeTimeoutRef.current = null;
    }
    updateCoords();
    setShowPopover(true);
  };

  const handleMouseLeave = () => {
    if (closeTimeoutRef.current) {
      clearTimeout(closeTimeoutRef.current);
    }
    closeTimeoutRef.current = setTimeout(() => {
      setShowPopover(false);
    }, 120);
  };

  const handleClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    if (closeTimeoutRef.current) {
      clearTimeout(closeTimeoutRef.current);
      closeTimeoutRef.current = null;
    }
    if (!showPopover) {
      updateCoords();
      setShowPopover(true);
    } else {
      setShowPopover(false);
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLSpanElement>) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      e.stopPropagation();
      if (closeTimeoutRef.current) {
        clearTimeout(closeTimeoutRef.current);
        closeTimeoutRef.current = null;
      }
      if (!showPopover) {
        updateCoords();
        setShowPopover(true);
      } else {
        setShowPopover(false);
      }
    } else if (e.key === 'Escape' && showPopover) {
      e.preventDefault();
      e.stopPropagation();
      setShowPopover(false);
    }
  };

  if (!trust) {
    return null;
  }

  const { kind, badgeClasses } = classifyTrustVisual(trust);
  const isSealBridge = Boolean(
    trust.primaryBridgeIsProvider && !(trust.shortestHops === 1 && !trust.viaGuarantor)
  );

  let Icon = Shield;
  let label = '';
  let fullCompactTooltip: string | undefined;
  let isCompactLeadOnly = false;

  if (kind === 'offender') {
    Icon = ShieldAlert;
    label = t('voucher.trustOffender');
  } else if (kind === 'own') {
    Icon = ShieldCheck;
    label = t('voucher.trustOwn');
  } else if (kind === 'verifiedHuman') {
    Icon = Shield;
    const fullLabel = t('voucher.trustVerifiedHuman', 'Echter Mensch · noch ohne Vertrauen');
    if (compact) {
      isCompactLeadOnly = true;
      label = t('voucher.trustVerifiedHumanCompact', 'Echter Mensch');
      fullCompactTooltip = fullLabel;
    } else {
      label = fullLabel;
    }
  } else if (kind === 'unknown') {
    Icon = Shield;
    label = t('voucher.trustUnknown');
  } else {
    Icon = isSealBridge ? BadgeCheck : kind === 'strong' ? ShieldCheck : Shield;

    const extra =
      trust.additionalPathsCount && trust.additionalPathsCount > 0
        ? ` ${t('voucher.trustAdditionalPaths', { count: trust.additionalPathsCount })}`
        : '';

    const signalLead =
      kind === 'strong'
        ? t('voucher.trustSignalStrong', 'Starke Verbindung')
        : kind === 'good'
          ? t('voucher.trustSignalGood', 'Gute Verbindung')
          : t('voucher.trustSignalFirst', 'Erste Verbindung');

    const sourceLabel = (() => {
      if (trust.shortestHops === 1 && !trust.viaGuarantor) {
        return t('voucher.trustSourceDirect', 'Direkter Kontakt');
      }
      if (trust.primaryBridgeIsProvider && trust.primaryBridgeName) {
        return trust.viaGuarantor
          ? t('voucher.trustSourceSealGuarantor', {
              name: trust.primaryBridgeName,
              defaultValue: `Bürge über Prüfsiegel ${trust.primaryBridgeName}`,
            })
          : t('voucher.trustSourceSeal', {
              name: trust.primaryBridgeName,
              defaultValue: `Prüfsiegel: ${trust.primaryBridgeName}`,
            });
      }
      if (trust.viaGuarantor && trust.primaryBridgeName) {
        return t('voucher.trustSourceGuarantor', {
          name: trust.primaryBridgeName,
          defaultValue: `Verbürgt von ${trust.primaryBridgeName}`,
        });
      }
      if (trust.primaryBridgeName) {
        return t('voucher.trustSourceContact', {
          name: trust.primaryBridgeName,
          defaultValue: `über ${trust.primaryBridgeName}`,
        });
      }
      return t('voucher.trustSourceNetwork', 'Vertrauensnetz');
    })();

    let fullLabel = '';
    if (isExpert) {
      if (trust.shortestHops === 1 && !trust.viaGuarantor) {
        fullLabel = t('voucher.trustDirect', { percent: trust.trustPercent }) + extra;
      } else if (trust.primaryBridgeIsProvider && trust.primaryBridgeName) {
        fullLabel =
          (trust.viaGuarantor
            ? t('voucher.trustViaSealGuarantor', {
                percent: trust.trustPercent,
                name: trust.primaryBridgeName,
              })
            : t('voucher.trustViaSeal', {
                percent: trust.trustPercent,
                name: trust.primaryBridgeName,
              })) + extra;
      } else if (trust.viaGuarantor && trust.primaryBridgeName) {
        fullLabel =
          t('voucher.trustViaGuarantor', {
            percent: trust.trustPercent,
            name: trust.primaryBridgeName,
          }) + extra;
      } else if (trust.primaryBridgeName) {
        fullLabel =
          t('voucher.trustViaContact', {
            percent: trust.trustPercent,
            name: trust.primaryBridgeName,
          }) + extra;
      } else {
        fullLabel =
          t('voucher.trustViaNetwork', { percent: trust.trustPercent }) + extra;
      }
    } else {
      fullLabel = `${signalLead} · ${sourceLabel}${extra}`;
    }

    if (compact) {
      isCompactLeadOnly = true;
      label = isExpert ? `${trust.trustPercent}%` : signalLead;
      fullCompactTooltip = fullLabel;
    } else {
      label = fullLabel;
    }
  }

  const sizeClasses =
    size === 'sm'
      ? 'text-[10px] px-2 py-0.5 gap-1'
      : 'text-xs px-2.5 py-1 gap-1.5';
  const iconSize = size === 'sm' ? 12 : 14;
  const canOpenAtlas = Boolean(navigation && trust.targetNodeKey);
  const hasPathPreview = Boolean(trust.bestPathNames && trust.bestPathNames.length > 0);
  const openAtlasLabel = t('wotAtlas.openInAtlas', 'Im Netzwerk-Atlas anzeigen');

  const handleOpenAtlas = (e: React.MouseEvent<HTMLButtonElement>) => {
    e.stopPropagation();
    if (!canOpenAtlas) return;
    if (closeTimeoutRef.current) {
      clearTimeout(closeTimeoutRef.current);
      closeTimeoutRef.current = null;
    }
    setShowPopover(false);
    openTrustTargetInAtlas(navigation, trust);
  };

  const pathListContent = hasPathPreview ? (
    <div className="flex flex-wrap items-center gap-1 font-mono text-[11px] text-sky-300">
      <span>{t('voucher.trustPathYou')}</span>
      {trust.bestPathNames.map((name, i) => {
        const isDidLike = !name || name.startsWith('did:') || name.includes('@did:');
        const displayName = isDidLike
          ? (isExpert && name ? name : t('contacts.unknownPerson', 'Unbekannte Person'))
          : name;
        return (
          <React.Fragment key={i}>
            <ArrowRight size={10} className="text-white/40" />
            <span>{displayName}</span>
          </React.Fragment>
        );
      })}
    </div>
  ) : null;

  return (
    <div
      className={`relative inline-flex items-center max-w-full ${
        isCompactLeadOnly ? 'shrink-0' : 'min-w-0'
      }`}
    >
      <span
        ref={badgeRef}
        data-testid="trust-badge"
        title={fullCompactTooltip}
        aria-label={fullCompactTooltip}
        onClick={interactive ? handleClick : undefined}
        onKeyDown={interactive ? handleKeyDown : undefined}
        onMouseEnter={interactive ? handleMouseEnter : undefined}
        onMouseLeave={interactive ? handleMouseLeave : undefined}
        className={`inline-flex items-center max-w-full ${isCompactLeadOnly ? 'shrink-0' : 'min-w-0'} font-bold rounded-full border select-none transition-colors ${interactive ? 'cursor-pointer ' : ''}${sizeClasses} ${badgeClasses} ${className}`}
        role={interactive ? 'button' : undefined}
        tabIndex={interactive ? 0 : undefined}
        aria-expanded={interactive ? showPopover : undefined}
      >
        <Icon size={iconSize} className="shrink-0" />
        <span className="truncate">{label}</span>
      </span>

      {interactive && showPopover && createPortal(
        <div
          ref={popoverRef}
          data-testid="trust-badge-popover"
          onClick={(e) => e.stopPropagation()}
          onMouseEnter={handleMouseEnter}
          onMouseLeave={handleMouseLeave}
          style={{
            position: 'fixed',
            top: `${coords.top}px`,
            left: `${coords.left}px`,
            transform: coords.isAbove ? 'translateY(-100%)' : undefined,
          }}
          className="z-[9999] w-72 p-3 bg-slate-900/95 backdrop-blur-md text-white rounded-2xl shadow-2xl border border-white/20 text-xs space-y-2 pointer-events-auto"
        >
          <div className="font-bold border-b border-white/10 pb-1 flex items-center justify-between gap-2 text-white/90">
            {canOpenAtlas && !hasPathPreview ? (
              <button
                type="button"
                data-testid="trust-badge-atlas-link"
                onClick={handleOpenAtlas}
                title={openAtlasLabel}
                aria-label={`${t('voucher.trustBadgeModalTitle')} – ${openAtlasLabel}`}
                className="inline-flex items-center gap-1 hover:text-sky-300 transition-colors cursor-pointer text-left rounded focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-sky-400"
              >
                <span>{t('voucher.trustBadgeModalTitle')}</span>
                <ArrowUpRight size={11} className="text-sky-300/80 shrink-0" aria-hidden="true" />
              </button>
            ) : (
              <span>{t('voucher.trustBadgeModalTitle')}</span>
            )}
            {isExpert && (
              <span data-testid="trust-badge-popover-percent" className="font-mono text-emerald-400">
                {trust.trustPercent}%
              </span>
            )}
          </div>

          <p className="text-white/80 leading-relaxed text-[11px]">
            {trust.blockedByOffender || voucherStatus?.toLowerCase() === 'quarantined'
              ? t('voucher.trustBadgeBlockedWarning')
              : kind === 'verifiedHuman'
                ? t(
                    'voucher.trustBadgeVerifiedHumanNote',
                    'Du hast diese Person lokal als echten Menschen bestätigt, aber noch kein Vertrauen eingestuft. Falls du sie im Alltag einschätzen kannst, kannst du sie im Adressbuch jederzeit höher einstufen.',
                  )
                : subject === 'person'
                  ? t(
                      'voucher.trustBadgeExplanationPerson',
                      'Diese Anzeige beschreibt deine persönliche Vertrauensnähe zu dieser Person über dein eigenes Netzwerk.',
                    )
                  : voucherStatus?.toLowerCase() === 'incomplete'
                    ? t(
                        'voucher.trustBadgeExplanationIncomplete',
                        'Die Vertrauensberechnung bezieht sich auf den Aussteller. Die Pflicht-Signaturen dieses Gutscheins sind noch unvollständig.',
                      )
                    : isExpert
                      ? t('voucher.trustBadgeExplanation')
                      : t(
                          'voucher.trustBadgeExplanationSimple',
                          'Dieser Gutschein ist mathematisch zu 100 % echt. Die Anzeige beschreibt deine persönliche Vertrauensnähe zum Aussteller über dein eigenes Netzwerk.',
                        )}
          </p>

          {(kind === 'first' || kind === 'good' || kind === 'strong') && (
            <p
              data-testid="trust-badge-subjective-note"
              className="text-white/75 leading-relaxed text-[11px] bg-white/5 border border-white/10 rounded-xl p-2"
            >
              {t(
                'voucher.trustBadgeSubjectiveNote',
                'Dieser Wert ist nur deine eigene Sicht über deine Kontakte. Selbst eine kleine Verbindung ist ein erster Hinweis – nicht „unzuverlässig“.',
              )}
            </p>
          )}

          {isSealBridge && (
            <p className="text-sky-200 leading-relaxed text-[11px] bg-sky-500/15 border border-sky-400/30 rounded-xl p-2">
              {t('voucher.trustBadgeSealNote')}
            </p>
          )}

          {trust.blockedByOffender && (
            <div className="p-2 bg-rose-500/20 border border-rose-500/30 rounded-xl text-rose-300 text-[11px]">
              {t('voucher.trustBadgeBlockedWarning')}
            </div>
          )}

          {hasPathPreview && (
            canOpenAtlas ? (
              <button
                type="button"
                data-testid="trust-badge-atlas-link"
                onClick={handleOpenAtlas}
                title={openAtlasLabel}
                aria-label={`${t('voucher.trustPathLabel')} – ${openAtlasLabel}`}
                className="w-full text-left pt-1.5 pb-1 px-1.5 -mx-1.5 border-t border-white/10 space-y-1 rounded-lg hover:bg-white/10 transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-sky-400"
              >
                <span className="text-[10px] uppercase font-bold text-white/50 tracking-wider inline-flex items-center gap-1">
                  <span>{t('voucher.trustPathLabel')}:</span>
                  <ArrowUpRight size={10} className="text-sky-300/80 shrink-0" aria-hidden="true" />
                </span>
                {pathListContent}
              </button>
            ) : (
              <div className="pt-1 border-t border-white/10 space-y-1">
                <span className="text-[10px] uppercase font-bold text-white/50 tracking-wider">
                  {t('voucher.trustPathLabel')}:
                </span>
                {pathListContent}
              </div>
            )
          )}

          {trust.additionalPathsCount > 0 && (
            <div className="text-[10px] text-white/60 font-medium">
              {t('voucher.trustAdditionalPathsCount', { count: trust.additionalPathsCount })}
            </div>
          )}
        </div>,
        document.body
      )}
    </div>
  );
};
