// src/components/contacts/ContactListItem.tsx
import React from 'react';
import { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';
import {
    AlertCircle,
    ArrowLeftRight,
    ArrowRight,
    Banknote,
    Building2,
    Clock,
    IdCard,
    MessageSquare,
    Server,
    ServerOff,
    ShieldCheck,
    Tag,
    Trash2,
    UserCheck,
} from 'lucide-react';
import { Contact, FrontendKnownCardSummary, FrontendSyncDescriptor } from '../../types';
import type { ResolvedCreatorBalance } from '../../hooks/useCreatorBalances';
import { useOptionalNavigation } from '../../context/NavigationContext';
import { wotService } from '../../services/wotService';
import { openTrustTargetInAtlas } from '../../utils/trustPresentation';
import { CreatorBalanceBadge } from '../common/CreatorBalanceBadge';
import { Advanced } from '../ui/Advanced';
import { TechId } from '../ui/TechId';
import { localizeContactTag } from './contactTagUtils';
import { formatSyncHostLabel } from '../../utils/syncUrl';
import { hasContactPostSync, isValidSlotHex64 } from '../../utils/syncCapability';
import { UserAvatar } from '../ui/UserAvatar';

export interface ContactListItemProps {
    contact: Contact;
    isGuardian: boolean;
    isGuardianWard: boolean;
    knownCard?: FrontendKnownCardSummary;
    creatorBalance?: ResolvedCreatorBalance | null;
    onOpenCard?: (did: string) => void;
    onMessageContact?: (contact: Contact) => void;
    onPayContact?: (contact: Contact) => void;
    onView: (contact: Contact) => void;
    onEdit: (contact: Contact) => void;
    onDelete: (did: string) => void;
}

export const TRUST_BADGE_STYLES: Record<number, { style: string; key: string }> = {
    3: { style: 'bg-emerald-50 text-emerald-800 border-emerald-200', key: 'contacts.trustLevel3' },
    2: { style: 'bg-teal-50 text-teal-800 border-teal-200', key: 'contacts.trustLevel2' },
    1: { style: 'bg-amber-50 text-amber-800 border-amber-200', key: 'contacts.trustLevel1' },
    0: { style: 'bg-slate-100 text-slate-700 border-slate-300', key: 'contacts.trustLevel0' },
};

export function getSyncEndpointBadgeMeta(syncEp: FrontendSyncDescriptor, t: TFunction) {
    const rawUrl = syncEp.writeUrl || syncEp.readUrl;
    const host = formatSyncHostLabel(rawUrl);

    const normalizedStatus = syncEp.status?.trim().toLowerCase();
    if (normalizedStatus === 'revoked') {
        const statusLabel = t('contacts.syncRevoked', 'Abgeschaltet');
        return {
            host,
            badgeColor: 'bg-rose-50 text-rose-800 border-rose-200 line-through',
            dotColor: 'bg-rose-600',
            isHealthy: false,
            statusLabel,
            tooltip: syncEp.revocationReason
                ? `${host} - ${statusLabel}: ${syncEp.revocationReason}`
                : `${host} - ${statusLabel}`,
        };
    }

    if (normalizedStatus === 'deprecating') {
        const statusLabel = t('contacts.syncDeprecating', 'Wird bald abgeschaltet');
        return {
            host,
            badgeColor: 'bg-amber-50 text-amber-800 border-amber-200',
            dotColor: 'bg-amber-500',
            isHealthy: false,
            statusLabel,
            tooltip: `${host} - ${statusLabel}`,
        };
    }

    const isPendingAuth = normalizedStatus === 'pending_auth';
    const isFailing =
        normalizedStatus === 'unreachable' || (!isPendingAuth && (syncEp.failCount ?? 0) > 0);

    if (isFailing) {
        const isHardUnreachable =
            syncEp.status === 'unreachable' || Boolean(syncEp.failCount && syncEp.failCount >= 3);
        const statusLabel = isHardUnreachable
            ? t('contacts.syncUnreachable')
            : t('contacts.syncWarning');
        return {
            host,
            badgeColor: isHardUnreachable
                ? 'bg-rose-50 text-rose-700 border-rose-200'
                : 'bg-amber-50 text-amber-700 border-amber-200',
            dotColor: isHardUnreachable ? 'bg-rose-500' : 'bg-amber-500',
            isHealthy: false,
            statusLabel,
            tooltip: `${host} - ${statusLabel} (${t('contacts.syncFailCount')} ${syncEp.failCount ?? 0})`,
        };
    }

    if (isPendingAuth) {
        if (isValidSlotHex64(syncEp.slotId)) {
            const statusLabel = t('contacts.syncReachable', 'Erreichbar');
            return {
                host,
                badgeColor: 'bg-emerald-50 text-emerald-700 border-emerald-200',
                dotColor: 'bg-emerald-500',
                isHealthy: true,
                statusLabel,
                tooltip: `${host} - ${statusLabel}`,
            };
        }
        const statusLabel = t('contacts.syncPendingAuth', 'Erreichbar, noch nicht freigeschaltet');
        return {
            host,
            badgeColor: 'bg-amber-50 text-amber-700 border-amber-200',
            dotColor: 'bg-amber-500',
            isHealthy: false,
            statusLabel,
            tooltip: `${host} - ${statusLabel}`,
        };
    }

    if (syncEp.status === 'active') {
        const statusLabel = t('contacts.syncAvailable', 'Abgleich bereit');
        const dateStr = syncEp.lastSeenAt
            ? new Date(syncEp.lastSeenAt * 1000).toLocaleTimeString([], {
                  hour: '2-digit',
                  minute: '2-digit',
              })
            : '';
        return {
            host,
            badgeColor: 'bg-emerald-50 text-emerald-700 border-emerald-200',
            dotColor: 'bg-emerald-500',
            isHealthy: true,
            statusLabel,
            tooltip: `${host} - ${statusLabel}${dateStr ? ` (${t('contacts.syncLastSeen')} ${dateStr})` : ''}`,
        };
    }

    const statusLabel = t('contacts.syncUnverified', 'Ungeprüft');
    return {
        host,
        badgeColor: 'bg-slate-50 text-slate-600 border-slate-200',
        dotColor: 'bg-slate-400',
        isHealthy: false,
        statusLabel,
        tooltip: `${host} (${statusLabel})`,
    };
}

export const PEER_LIST_INACTIVE_SECS = 90 * 86_400;
export const PEER_LIST_STALE_SECS = 31_536_000;

export function getPeerListAgeState(
    hasPeerList?: boolean,
    peerListUpdatedAt?: number | null,
    nowSecs: number = Date.now() / 1000,
): { isInactive: boolean; isStale: boolean; updatedDateLabel: string | null } {
    if (!hasPeerList || !peerListUpdatedAt) {
        return { isInactive: false, isStale: false, updatedDateLabel: null };
    }
    const ageSecs = nowSecs - peerListUpdatedAt;
    const updatedDateLabel = new Date(peerListUpdatedAt * 1000).toLocaleDateString();
    return {
        isInactive: ageSecs > PEER_LIST_INACTIVE_SECS,
        isStale: ageSecs > PEER_LIST_STALE_SECS,
        updatedDateLabel,
    };
}

/**
 * Address book contact card with trust badge, mutual-contact & inactivity hints,
 * Expert-mode DID/sync endpoint rows, and flush footer with tags and actions.
 */
export const ContactListItem: React.FC<ContactListItemProps> = ({
    contact,
    isGuardian,
    isGuardianWard,
    knownCard,
    creatorBalance,
    onOpenCard,
    onMessageContact,
    onPayContact,
    onView,
    onEdit,
    onDelete,
}) => {
    const { t } = useTranslation();

    const hasPersonalName = Boolean(contact.profile.firstName || contact.profile.lastName);
    const displayName = hasPersonalName
        ? `${contact.profile.firstName || ''} ${contact.profile.lastName || ''}`.trim()
        : contact.profile.organization ||
          contact.profile.community ||
          t('contacts.unnamedIdentity');
    const orgLine = hasPersonalName
        ? contact.profile.organization || contact.profile.community
        : undefined;

    const trustBadge =
        contact.trustLevel !== null && contact.trustLevel !== undefined
            ? TRUST_BADGE_STYLES[contact.trustLevel]
            : undefined;
    const isUnratedActionable = !trustBadge;
    const navigation = useOptionalNavigation();
    const openingAtlasRef = React.useRef(false);
    const canOpenAtlas = Boolean(navigation && (contact.trustLevel ?? 0) >= 1);

    const handleOpenAtlas = async (e: React.MouseEvent<HTMLButtonElement>) => {
        e.stopPropagation();
        if (!canOpenAtlas || openingAtlasRef.current) return;
        openingAtlasRef.current = true;
        try {
            const trust = await wotService.evaluateVoucherTrustPreview(contact.did, []);
            openTrustTargetInAtlas(navigation, trust);
        } catch {
            // Leave address book cleanly open if trust preview fails
        } finally {
            openingAtlasRef.current = false;
        }
    };

    const hasMessagePostSync = hasContactPostSync(contact);
    const {
        isInactive: isPeerListInactive,
        isStale: isPeerListStale,
        updatedDateLabel: peerListDateLabel,
    } = getPeerListAgeState(contact.hasPeerList, contact.peerListUpdatedAt);
    const isMutual = Boolean(contact.isMutualContact);
    const peerListSyncedTooltip = peerListDateLabel
        ? `${t('contacts.peerListSyncedHint', 'Du hast die öffentlichen Vertrauenseinstufungen dieses Kontakts erhalten, damit euer Vertrauensnetz abgeglichen werden kann.')} (${t('contacts.peerListLastUpdated', { date: peerListDateLabel, defaultValue: `Stand: ${peerListDateLabel}` })})`
        : t(
              'contacts.peerListSyncedHint',
              'Du hast die öffentlichen Vertrauenseinstufungen dieses Kontakts erhalten, damit euer Vertrauensnetz abgeglichen werden kann.',
          );
    const peerListInactiveTooltip = t(
        'contacts.peerListInactiveHint',
        'Seit über 3 Monaten keine aktualisierte Vertrauensliste erhalten (kann auch bedeuten: kein Online-Postfach oder ältere App-Version).',
    );
    const hasSyncs = Boolean(contact.syncs && contact.syncs.length > 0);

    const handleCardClick = (e: React.MouseEvent<HTMLDivElement>) => {
        const target = e.target as HTMLElement | null;
        if (target?.closest('button, a, [data-no-card-click]')) {
            return;
        }
        onView(contact);
    };

    return (
        <div className="group h-full">
            <div
                data-testid={`view-contact-${contact.did}`}
                onClick={handleCardClick}
                className="relative h-full bg-white border border-theme-subtle rounded-[24px] p-5 flex flex-col cursor-pointer group-hover:border-theme-primary/30 group-hover:shadow-premium focus-within:ring-2 focus-within:ring-theme-primary/40 transition-all"
            >
                <button
                    type="button"
                    onClick={() => onView(contact)}
                    aria-label={displayName}
                    className="sr-only"
                />

                <div className="relative flex flex-col h-full">
                    {/* Header: Avatar left, readable name & optional org/DID right */}
                    <div className="flex items-start gap-3.5 mb-3.5">
                        <div className="relative shrink-0">
                            <div className="w-11 h-11 rounded-[16px] overflow-hidden border border-theme-subtle group-hover:border-theme-primary/30 transition-all p-0.5 bg-white shadow-inner flex items-center justify-center">
                                <UserAvatar
                                    size={40}
                                    rounded="xl"
                                    pictureUrl={contact.profile.pictureUrl}
                                    name={displayName}
                                />
                            </div>
                            {isUnratedActionable && (
                                <button
                                    type="button"
                                    data-testid="contact-unrated-indicator"
                                    onClick={() => onEdit(contact)}
                                    aria-label={t('contacts.unratedOverviewTooltip', 'Noch nicht eingestuft – klicken zum Einstufen')}
                                    title={t('contacts.unratedOverviewTooltip', 'Noch nicht eingestuft – klicken zum Einstufen')}
                                    className="absolute -top-1 -right-1 z-10 w-5 h-5 rounded-full bg-amber-500 hover:bg-amber-600 text-white border-2 border-white shadow-sm flex items-center justify-center cursor-pointer transition-colors focus:outline-none focus:ring-2 focus:ring-amber-400"
                                >
                                    <AlertCircle size={11} strokeWidth={2.5} aria-hidden="true" />
                                </button>
                            )}
                        </div>

                        <div className="min-w-0 flex-1">
                            <h3 className="text-base font-black text-theme-secondary tracking-tight leading-snug break-words group-hover:text-theme-primary transition-colors">
                                {displayName}
                            </h3>

                            {orgLine && (
                                <div className="flex items-center gap-1 mt-0.5 text-theme-light min-w-0">
                                    <Building2 size={12} className="shrink-0" aria-hidden="true" />
                                    <span className="text-xs font-semibold truncate">{orgLine}</span>
                                </div>
                            )}

                            <Advanced>
                                <div
                                    data-no-card-click
                                    className="flex items-center gap-1.5 mt-1.5 w-fit max-w-full"
                                >
                                    <TechId value={contact.did} kind="did" compact />
                                </div>
                            </Advanced>
                        </div>
                    </div>

                    {/* Body: Badges, mutual/inactivity hints, and Expert postbox rows */}
                    <div className="flex-1 flex flex-col">
                        <div className="flex items-center gap-1.5 flex-wrap mb-2.5">
                            {isGuardian && (
                                <span
                                    title={t('backup.addressBookGuardianBadge')}
                                    className="px-2 py-0.5 rounded-md text-[9px] font-black uppercase tracking-wider border shadow-sm bg-purple-50 text-purple-800 border-purple-200 flex items-center gap-1"
                                >
                                    <ShieldCheck size={10} />
                                    {t('backup.socialRecoveryStatusLabel')}
                                </span>
                            )}

                            {isGuardianWard && (
                                <button
                                    type="button"
                                    data-testid={`open-ward-release-${contact.did}`}
                                    onClick={() =>
                                        window.dispatchEvent(
                                            new CustomEvent('humoco:open-guardian-release', {
                                                detail: { ownerDid: contact.did },
                                            }),
                                        )
                                    }
                                    title={t('backup.guardianWardBadgeHint')}
                                    className="pointer-events-auto relative z-10 px-2 py-0.5 rounded-md text-[9px] font-black uppercase tracking-wider border shadow-sm bg-sky-50 hover:bg-sky-100 text-sky-800 border-sky-200 flex items-center gap-1 cursor-pointer transition-colors"
                                >
                                    <UserCheck size={10} />
                                    {t('backup.addressBookOpenRelease')}
                                </button>
                            )}

                            {trustBadge ? (
                                canOpenAtlas ? (
                                    <button
                                        type="button"
                                        data-testid="contact-trust-atlas-link"
                                        onClick={(e) => void handleOpenAtlas(e)}
                                        title={`${t('contacts.trustLevelHint')} – ${t('wotAtlas.openInAtlas', 'Im Netzwerk-Atlas anzeigen')}`}
                                        aria-label={`${t(trustBadge.key)} – ${t('wotAtlas.openInAtlas', 'Im Netzwerk-Atlas anzeigen')}`}
                                        className={`pointer-events-auto relative z-10 px-2 py-0.5 rounded-md text-[9px] font-black uppercase tracking-wider border shadow-sm cursor-pointer hover:opacity-85 transition-opacity focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-theme-primary/40 ${trustBadge.style}`}
                                    >
                                        {t(trustBadge.key)}
                                    </button>
                                ) : (
                                    <span
                                        title={t('contacts.trustLevelHint')}
                                        className={`px-2 py-0.5 rounded-md text-[9px] font-black uppercase tracking-wider border shadow-sm ${trustBadge.style}`}
                                    >
                                        {t(trustBadge.key)}
                                    </span>
                                )
                            ) : isUnratedActionable ? (
                                <button
                                    type="button"
                                    data-testid="contact-unrated-badge"
                                    onClick={() => onEdit(contact)}
                                    title={t('contacts.unratedOverviewTooltip', 'Noch nicht eingestuft – klicken zum Einstufen')}
                                    className="pointer-events-auto relative z-10 px-2 py-0.5 rounded-md text-[9px] font-black uppercase tracking-wider border shadow-sm bg-amber-50 hover:bg-amber-100 text-amber-800 border-amber-300 flex items-center gap-1 cursor-pointer transition-colors"
                                >
                                    <AlertCircle size={10} aria-hidden="true" />
                                    <span>{t('contacts.trustLevelUnrated')}</span>
                                </button>
                            ) : (
                                <span
                                    title={t('contacts.trustLevelHint')}
                                    className="px-2 py-0.5 rounded-md text-[9px] font-black uppercase tracking-wider border shadow-sm bg-slate-50 text-slate-500 border-slate-200"
                                >
                                    {t('contacts.trustLevelUnrated')}
                                </span>
                            )}

                            {isMutual ? (
                                <span
                                    data-testid="contact-mutual-indicator"
                                    title={t(
                                        'contacts.mutualContactHint',
                                        'Ihr habt euch gegenseitig als Kontakt hinterlegt – Vertrauensinfos fließen in beide Richtungen.',
                                    )}
                                    aria-label={t('contacts.mutualContactLabel', 'Gegenseitiger Kontakt')}
                                    className="inline-flex items-center justify-center w-5 h-5 rounded-md border bg-emerald-50 text-emerald-700 border-emerald-200"
                                >
                                    <ArrowLeftRight size={11} aria-hidden="true" />
                                </span>
                            ) : (
                                <span
                                    data-testid="contact-one-sided-indicator"
                                    title={t(
                                        'contacts.oneSidedContactHint',
                                        'Noch einseitig – diese Person hat dir (noch) keine Vertrauensliste mit deinem Kontakt geteilt.',
                                    )}
                                    aria-label={t('contacts.oneSidedContactLabel', 'Einseitiger Kontakt')}
                                    className="inline-flex items-center justify-center w-5 h-5 rounded-md border bg-slate-50 text-slate-500 border-slate-200/80"
                                >
                                    <ArrowRight size={11} aria-hidden="true" />
                                </span>
                            )}

                            {isPeerListInactive && (
                                <span
                                    data-testid="contact-peer-inactive-indicator"
                                    title={
                                        peerListDateLabel
                                            ? `${peerListInactiveTooltip} (${t('contacts.peerListLastUpdated', { date: peerListDateLabel, defaultValue: `Stand: ${peerListDateLabel}` })})`
                                            : peerListInactiveTooltip
                                    }
                                    aria-label={t('contacts.peerListInactiveLabel', 'Lange keine Aktualisierung erhalten')}
                                    className={`inline-flex items-center justify-center w-5 h-5 rounded-md border ${
                                        isPeerListStale
                                            ? 'bg-amber-50 text-amber-700 border-amber-200'
                                            : 'bg-slate-50 text-slate-500 border-slate-200'
                                    }`}
                                >
                                    <Clock size={11} aria-hidden="true" />
                                </span>
                            )}

                            {knownCard && onOpenCard && (
                                <button
                                    type="button"
                                    data-testid={`open-contact-card-${contact.did}`}
                                    onClick={() => onOpenCard(contact.did)}
                                    className="pointer-events-auto relative z-10 px-2 py-0.5 rounded-md text-[9px] font-black uppercase tracking-wider border shadow-sm bg-theme-primary/5 hover:bg-theme-primary/15 text-theme-primary border-theme-primary/25 flex items-center gap-1 cursor-pointer transition-colors"
                                >
                                    <IdCard size={10} />
                                    <span>{t('contacts.openCardBtn', 'Visitenkarte')}</span>
                                    {knownCard.activeAdsCount > 0 && (
                                        <span className="px-1 py-0 rounded-full bg-theme-primary text-white text-[8px] leading-tight">
                                            {knownCard.activeAdsCount}
                                        </span>
                                    )}
                                </button>
                            )}

                            <CreatorBalanceBadge balance={creatorBalance} />
                        </div>

                        <Advanced>
                            <div className="flex flex-col items-start gap-1.5 mb-3">
                                {contact.hasPeerList &&
                                    (isPeerListStale ? (
                                        <span
                                            title={
                                                peerListDateLabel
                                                    ? `${t('contacts.peerListStaleHint')} (${t('contacts.peerListLastUpdated', { date: peerListDateLabel, defaultValue: `Stand: ${peerListDateLabel}` })})`
                                                    : t('contacts.peerListStaleHint')
                                            }
                                            className="px-2 py-0.5 rounded-md text-[9px] font-black uppercase tracking-wider bg-amber-50 text-amber-700 border border-amber-200"
                                        >
                                            {t('contacts.peerListStale')}
                                        </span>
                                    ) : (
                                        <span
                                            title={peerListSyncedTooltip}
                                            className="px-2 py-0.5 rounded-md text-[9px] font-black uppercase tracking-wider bg-indigo-50 text-indigo-700 border border-indigo-200"
                                        >
                                            {t('contacts.peerListSynced')}
                                        </span>
                                    ))}

                                {hasSyncs ? (
                                    <div
                                        data-testid="contact-has-sync-badge"
                                        className="flex flex-col items-start gap-1 w-full"
                                    >
                                        {contact.syncs!.map((syncEp, idx) => {
                                            const meta = getSyncEndpointBadgeMeta(syncEp, t);
                                            const chipStyle = meta.isHealthy
                                                ? 'bg-slate-50/80 text-theme-secondary border-theme-subtle/70'
                                                : meta.badgeColor;
                                            return (
                                                <span
                                                    key={`${syncEp.writeUrl || syncEp.readUrl}-${idx}`}
                                                    className={`max-w-full px-2 py-0.5 rounded-md text-[10px] font-medium border flex items-center gap-1.5 ${chipStyle}`}
                                                    title={meta.tooltip}
                                                >
                                                    <span
                                                        className={`w-1.5 h-1.5 rounded-full shrink-0 ${meta.dotColor}`}
                                                        aria-hidden="true"
                                                    />
                                                    <Server size={10} className="shrink-0 opacity-70" aria-hidden="true" />
                                                    <span className="font-mono truncate">{meta.host}</span>
                                                </span>
                                            );
                                        })}
                                    </div>
                                ) : (
                                    <span
                                        data-testid="contact-no-sync-badge"
                                        title={t(
                                            'contacts.noSyncTooltip',
                                            'Zahlungen und Nachrichten können nur vor Ort per QR-Code oder Datei getauscht werden.',
                                        )}
                                        className="inline-flex items-center gap-1.5 text-[10px] font-medium text-theme-light/80"
                                    >
                                        <ServerOff size={11} className="shrink-0" aria-hidden="true" />
                                        <span>{t('contacts.noSync', 'Kein Online-Postfach')}</span>
                                    </span>
                                )}
                            </div>
                        </Advanced>

                        {/* Footer: Tags left, action icons flush bottom-right */}
                        <div className="mt-auto pt-3 border-t border-theme-subtle/40 flex items-center justify-between gap-2">
                            <div className="flex flex-wrap items-center gap-1.5 min-w-0">
                                {contact.tags.slice(0, 1).map((tag) => (
                                    <span
                                        key={tag}
                                        className="flex items-center gap-1 px-2 py-0.5 bg-white border border-theme-subtle/50 rounded-lg text-[9px] uppercase tracking-widest font-black text-theme-light shadow-sm"
                                    >
                                        <Tag size={8} />
                                        {localizeContactTag(tag, t)}
                                    </span>
                                ))}
                                <Advanced>
                                    {contact.tags.slice(1).map((tag) => (
                                        <span
                                            key={tag}
                                            className="flex items-center gap-1 px-2 py-0.5 bg-white border border-theme-subtle/50 rounded-lg text-[9px] uppercase tracking-widest font-black text-theme-light shadow-sm"
                                        >
                                            <Tag size={8} />
                                            {localizeContactTag(tag, t)}
                                        </span>
                                    ))}
                                    {contact.tags.length === 0 && (
                                        <span className="text-[9px] font-black uppercase tracking-widest text-theme-light/40 italic">
                                            {t('contacts.noTagsAssigned')}
                                        </span>
                                    )}
                                </Advanced>
                            </div>

                            <div className="flex items-center gap-0.5 shrink-0">
                                {onMessageContact && hasMessagePostSync && (
                                    <button
                                        type="button"
                                        data-testid={`message-contact-${contact.did}`}
                                        onClick={() => onMessageContact(contact)}
                                        className="pointer-events-auto relative z-10 p-2 hover:bg-theme-primary/10 rounded-xl text-theme-light hover:text-theme-primary transition-all cursor-pointer"
                                        title={t('messages.writeMessageBtn', 'Nachricht senden')}
                                        aria-label={t('messages.writeMessageBtn', 'Nachricht senden')}
                                    >
                                        <MessageSquare size={17} />
                                    </button>
                                )}
                                {onPayContact && (
                                    <button
                                        type="button"
                                        data-testid={`pay-contact-${contact.did}`}
                                        onClick={() => onPayContact(contact)}
                                        className="pointer-events-auto relative z-10 p-2 hover:bg-theme-primary/10 rounded-xl text-theme-light hover:text-theme-primary transition-all cursor-pointer"
                                        title={t('contacts.payContact')}
                                        aria-label={t('contacts.payContact')}
                                    >
                                        <Banknote size={17} />
                                    </button>
                                )}
                                <button
                                    type="button"
                                    onClick={() => onDelete(contact.did)}
                                    className="pointer-events-auto relative z-10 p-2 hover:bg-rose-50 rounded-xl text-theme-light hover:text-rose-500 transition-all cursor-pointer"
                                    title={t('contacts.removeContact')}
                                    aria-label={t('contacts.removeContact')}
                                >
                                    <Trash2 size={17} />
                                </button>
                            </div>
                        </div>
                    </div>
                </div>
            </div>
        </div>
    );
};
