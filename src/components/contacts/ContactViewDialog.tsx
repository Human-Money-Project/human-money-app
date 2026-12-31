// src/components/contacts/ContactViewDialog.tsx
import React, { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
    AlertCircle,
    ArrowLeftRight,
    ArrowRight,
    Banknote,
    Building2,
    Check,
    Clock,
    Edit3,
    IdCard,
    Link2,
    MessageSquare,
    Server,
    Share2,
    ShieldCheck,
    Tag,
    Trash2,
    Unlink,
    UserCheck,
} from 'lucide-react';
import type { Contact, FrontendKnownCardSummary } from '../../types';
import {
    formatGroupedContactName,
    getContactGroupMembers,
    getGroupDisplayName,
    resolveContactAccountSuffix,
} from '../../utils/contactGrouping';
import type { ResolvedCreatorBalance } from '../../hooks/useCreatorBalances';
import { useOptionalNavigation } from '../../context/NavigationContext';
import { wotService } from '../../services/wotService';
import { openTrustTargetInAtlas } from '../../utils/trustPresentation';
import { copyToClipboard } from '../../utils/clipboard';
import { buildContactUri, normalizeSyncUrlInput, wrapShareLink } from '../../utils/humocoUri';
import { hasContactPostSync } from '../../utils/syncCapability';
import { CreatorBalanceBadge } from '../common/CreatorBalanceBadge';
import { Advanced } from '../ui/Advanced';
import { Button } from '../ui/Button';
import { ModalShell } from '../ui/ModalShell';
import { TechId } from '../ui/TechId';
import { UserAvatar } from '../ui/UserAvatar';
import { localizeContactTag } from './contactTagUtils';
import {
    getPeerListAgeState,
    getSyncEndpointBadgeMeta,
    TRUST_BADGE_STYLES,
} from './ContactListItem';

export interface ContactViewDialogProps {
    contact: Contact | null;
    isGuardian?: boolean;
    isGuardianWard?: boolean;
    knownCard?: FrontendKnownCardSummary;
    creatorBalance?: ResolvedCreatorBalance | null;
    onClose: () => void;
    onEdit: (contact: Contact) => void;
    onDelete: (did: string) => void;
    onMessageContact?: (contact: Contact) => void;
    onPayContact?: (contact: Contact) => void;
    onOpenCard?: (did: string) => void;
    allContacts?: readonly Contact[];
    onSelectContact?: (contact: Contact) => void;
    onGroupContact?: (contact: Contact) => void;
    onUnlinkContact?: (contact: Contact) => void;
}

function buildPublicContactShareUri(contact: Contact): string {
    const firstLast = `${contact.profile.firstName || ''} ${contact.profile.lastName || ''}`.trim();
    const realName =
        firstLast ||
        contact.profile.organization?.trim() ||
        contact.profile.community?.trim() ||
        undefined;

    const syncUrls: string[] = [];
    const seen = new Set<string>();
    for (const syncEp of contact.syncs ?? []) {
        if (syncUrls.length >= 3) break;
        const isRevoked = (syncEp.status ?? '').trim().toLowerCase() === 'revoked';
        const rawUrl = isRevoked
            ? syncEp.replacement?.writeUrl?.trim() || syncEp.replacement?.readUrl?.trim() || ''
            : syncEp.writeUrl?.trim() || syncEp.readUrl?.trim() || '';
        if (!rawUrl) continue;
        const normKey = normalizeSyncUrlInput(rawUrl).toLowerCase();
        if (!normKey || seen.has(normKey)) continue;
        seen.add(normKey);
        syncUrls.push(rawUrl);
    }

    return buildContactUri({
        did: contact.did,
        name: realName,
        syncUrls: syncUrls.length > 0 ? syncUrls : undefined,
    });
}

export const ContactViewDialog: React.FC<ContactViewDialogProps> = ({
    contact,
    isGuardian = false,
    isGuardianWard = false,
    knownCard,
    creatorBalance,
    onClose,
    onEdit,
    onDelete,
    onMessageContact,
    onPayContact,
    onOpenCard,
    allContacts,
    onSelectContact,
    onGroupContact,
    onUnlinkContact,
}) => {
    const { t } = useTranslation();
    const [shareCopied, setShareCopied] = useState(false);
    const copyResetTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    const mountedRef = useRef(true);

    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
            if (copyResetTimerRef.current) {
                clearTimeout(copyResetTimerRef.current);
            }
        };
    }, []);

    const navigation = useOptionalNavigation();
    const openingAtlasRef = useRef(false);

    useEffect(() => {
        setShareCopied(false);
        if (copyResetTimerRef.current) {
            clearTimeout(copyResetTimerRef.current);
            copyResetTimerRef.current = null;
        }
    }, [contact?.did]);

    if (!contact) return null;

    const handleShareContact = async () => {
        const uri = buildPublicContactShareUri(contact);
        const shareUri = wrapShareLink(uri) ?? uri;
        const ok = await copyToClipboard(shareUri);
        if (!mountedRef.current || !ok) return;
        setShareCopied(true);
        if (copyResetTimerRef.current) {
            clearTimeout(copyResetTimerRef.current);
        }
        copyResetTimerRef.current = setTimeout(() => {
            if (mountedRef.current) {
                setShareCopied(false);
            }
        }, 2500);
    };

    const groupMembers =
        allContacts && contact.groupId
            ? getContactGroupMembers(allContacts, contact.groupId)
            : [];
    const isGrouped = groupMembers.length >= 2;
    const groupDisplayName = isGrouped ? getGroupDisplayName(groupMembers) : '';
    const displayName = isGrouped && allContacts
        ? formatGroupedContactName(contact, allContacts, t('contacts.unnamedIdentity'))
        : contact.profile.firstName || contact.profile.lastName
          ? `${contact.profile.firstName || ''} ${contact.profile.lastName || ''}`.trim()
          : contact.profile.organization ||
            contact.profile.community ||
            t('contacts.unnamedIdentity');
    const orgLine =
        contact.profile.firstName || contact.profile.lastName
            ? contact.profile.organization || contact.profile.community
            : undefined;
    const trustBadge =
        contact.trustLevel !== null && contact.trustLevel !== undefined
            ? TRUST_BADGE_STYLES[contact.trustLevel]
            : undefined;
    const canOpenAtlas = Boolean(navigation && (contact.trustLevel ?? 0) >= 1);

    const handleOpenAtlas = async () => {
        if (!canOpenAtlas || openingAtlasRef.current) return;
        openingAtlasRef.current = true;
        try {
            const trust = await wotService.evaluateVoucherTrustPreview(contact.did, []);
            openTrustTargetInAtlas(navigation, trust);
        } catch {
            // Leave dialog open cleanly if trust preview fails
        } finally {
            openingAtlasRef.current = false;
        }
    };
    const hasMessagePostSync = hasContactPostSync(contact);
    const trimmedNotes = (contact.notes || '').trim();
    const hasTags = contact.tags.length > 0;
    const hasSyncs = Boolean(contact.syncs && contact.syncs.length > 0);
    const isMutual = Boolean(contact.isMutualContact);
    const {
        isInactive: isPeerListInactive,
        isStale: isPeerListStale,
        updatedDateLabel: peerListDateLabel,
    } = getPeerListAgeState(contact.hasPeerList, contact.peerListUpdatedAt);

    return (
        <ModalShell
            isOpen={true}
            onClose={onClose}
            maxWidth="md"
            ariaLabel={displayName}
            title={
                <div className="flex items-center gap-3 min-w-0 pr-1">
                    <div className="w-11 h-11 rounded-2xl overflow-hidden border border-theme-subtle bg-white shrink-0 flex items-center justify-center">
                        <UserAvatar
                            size={40}
                            rounded="xl"
                            pictureUrl={contact.profile.pictureUrl}
                            name={displayName}
                        />
                    </div>
                    <div className="min-w-0 flex-1">
                        <p className="text-base font-black text-theme-primary tracking-tight truncate leading-tight">
                            {displayName}
                        </p>
                        {orgLine && (
                            <p className="text-xs font-semibold text-theme-light flex items-center gap-1 truncate mt-0.5">
                                <Building2 size={12} className="shrink-0" aria-hidden="true" />
                                <span className="truncate">{orgLine}</span>
                            </p>
                        )}
                    </div>
                    <button
                        type="button"
                        data-testid="contact-view-edit-button"
                        onClick={() => onEdit(contact)}
                        title={t('contacts.editProfile')}
                        aria-label={t('contacts.editProfile')}
                        className="p-2 rounded-xl text-theme-light hover:text-theme-primary hover:bg-theme-subtle/20 transition-colors cursor-pointer shrink-0 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-theme-primary/40"
                    >
                        <Edit3 size={18} />
                    </button>
                </div>
            }
            footer={
                <div className="flex flex-wrap items-center justify-between gap-2 w-full">
                    <div className="flex flex-wrap items-center gap-1.5">
                        {onMessageContact && hasMessagePostSync && (
                            <Button
                                type="button"
                                size="sm"
                                variant="secondary"
                                data-testid="contact-view-message-button"
                                onClick={() => onMessageContact(contact)}
                                className="gap-1.5 text-xs"
                            >
                                <MessageSquare size={14} />
                                <span>{t('messages.writeMessageBtn', 'Nachricht senden')}</span>
                            </Button>
                        )}
                        {onPayContact && (
                            <Button
                                type="button"
                                size="sm"
                                variant="secondary"
                                data-testid="contact-view-pay-button"
                                onClick={() => {
                                    onClose();
                                    onPayContact(contact);
                                }}
                                className="gap-1.5 text-xs"
                            >
                                <Banknote size={14} />
                                <span>{t('contacts.payContact')}</span>
                            </Button>
                        )}
                        <Button
                            type="button"
                            size="sm"
                            variant={shareCopied ? 'secondary' : 'outline'}
                            data-testid="contact-view-share-button"
                            onClick={() => void handleShareContact()}
                            className={`gap-1.5 text-xs ${
                                shareCopied
                                    ? 'border-emerald-300 bg-emerald-50 text-emerald-800 hover:bg-emerald-100 hover:border-emerald-400'
                                    : ''
                            }`}
                        >
                            {shareCopied ? <Check size={14} /> : <Share2 size={14} />}
                            <span>
                                {shareCopied ? t('common.copied') : t('contacts.shareContactBtn')}
                            </span>
                        </Button>
                        {onGroupContact && (
                            <Button
                                type="button"
                                size="sm"
                                variant="outline"
                                data-testid="contact-view-group-button"
                                onClick={() => onGroupContact(contact)}
                                className="gap-1.5 text-xs"
                            >
                                <Link2 size={14} />
                                <span>{t('contacts.groupActionBtn', 'Gruppieren')}</span>
                            </Button>
                        )}
                        {isGrouped && onUnlinkContact && (
                            <Button
                                type="button"
                                size="sm"
                                variant="outline"
                                data-testid="contact-view-unlink-button"
                                onClick={() => onUnlinkContact(contact)}
                                className="gap-1.5 text-xs"
                            >
                                <Unlink size={14} />
                                <span>{t('contacts.unlinkActionBtn', 'Lösen')}</span>
                            </Button>
                        )}
                        {knownCard && onOpenCard && (
                            <Button
                                type="button"
                                size="sm"
                                variant="outline"
                                data-testid="contact-view-card-button"
                                onClick={() => {
                                    onClose();
                                    onOpenCard(contact.did);
                                }}
                                className="gap-1.5 text-xs"
                            >
                                <IdCard size={14} />
                                <span>{t('contacts.openCardBtn', 'Visitenkarte')}</span>
                            </Button>
                        )}
                    </div>
                    <div className="flex items-center gap-1.5 ml-auto">
                        <button
                            type="button"
                            data-testid="contact-view-delete-button"
                            onClick={() => onDelete(contact.did)}
                            title={t('contacts.removeContact')}
                            aria-label={t('contacts.removeContact')}
                            className="p-2 rounded-xl text-theme-light hover:text-rose-500 hover:bg-rose-50 transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rose-300"
                        >
                            <Trash2 size={16} />
                        </button>
                        <Button type="button" size="sm" variant="outline" onClick={onClose}>
                            {t('common.close')}
                        </Button>
                    </div>
                </div>
            }
        >
            <div data-testid="contact-view-dialog" className="space-y-3.5 py-1">
                {isGrouped && (
                    <div
                        data-testid="contact-view-group-switcher"
                        className="flex flex-wrap items-center gap-1.5 p-2 rounded-xl bg-theme-primary/5 border border-theme-primary/15"
                    >
                        <span className="text-[10px] font-black uppercase tracking-wider text-theme-light mr-1">
                            {t('contacts.groupAccountsSwitcherLabel', 'Konten')}:
                        </span>
                        {groupMembers.map((member) => {
                            const active = member.did === contact.did;
                            const suffix = resolveContactAccountSuffix(
                                member,
                                groupMembers,
                                groupDisplayName,
                            );
                            return (
                                <button
                                    key={member.did}
                                    type="button"
                                    data-testid={`contact-view-switch-${member.did}`}
                                    aria-pressed={active}
                                    onClick={() => {
                                        if (!active) onSelectContact?.(member);
                                    }}
                                    className={`px-2.5 py-1 rounded-lg text-xs font-bold border transition-colors cursor-pointer ${
                                        active
                                            ? 'bg-theme-primary text-white border-theme-primary'
                                            : 'bg-white text-theme-secondary border-theme-subtle hover:border-theme-primary/40'
                                    }`}
                                >
                                    {suffix}
                                </button>
                            );
                        })}
                    </div>
                )}
                <div className="flex flex-wrap items-center gap-1.5">
                    {trustBadge ? (
                        canOpenAtlas ? (
                            <button
                                type="button"
                                data-testid="contact-view-trust-atlas-link"
                                onClick={() => void handleOpenAtlas()}
                                title={`${t('contacts.trustLevelHint')} – ${t('wotAtlas.openInAtlas', 'Im Netzwerk-Atlas anzeigen')}`}
                                aria-label={`${t(trustBadge.key)} – ${t('wotAtlas.openInAtlas', 'Im Netzwerk-Atlas anzeigen')}`}
                                className={`px-2.5 py-1 rounded-lg text-[10px] font-black uppercase tracking-wider border cursor-pointer hover:opacity-85 transition-opacity focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-theme-primary/40 ${trustBadge.style}`}
                            >
                                {t(trustBadge.key)}
                            </button>
                        ) : (
                            <span
                                title={t('contacts.trustLevelHint')}
                                className={`px-2.5 py-1 rounded-lg text-[10px] font-black uppercase tracking-wider border ${trustBadge.style}`}
                            >
                                {t(trustBadge.key)}
                            </span>
                        )
                    ) : (
                        <button
                            type="button"
                            data-testid="contact-view-unrated-button"
                            onClick={() => onEdit(contact)}
                            className="px-2.5 py-1 rounded-lg text-[10px] font-black uppercase tracking-wider border bg-amber-50 hover:bg-amber-100 text-amber-800 border-amber-300 flex items-center gap-1 cursor-pointer transition-colors"
                        >
                            <AlertCircle size={11} aria-hidden="true" />
                            <span>{t('contacts.trustLevelUnrated')}</span>
                        </button>
                    )}

                    {isGuardian && (
                        <span className="px-2.5 py-1 rounded-lg text-[10px] font-black uppercase tracking-wider border bg-purple-50 text-purple-800 border-purple-200 flex items-center gap-1">
                            <ShieldCheck size={11} aria-hidden="true" />
                            {t('backup.socialRecoveryStatusLabel')}
                        </span>
                    )}

                    {isGuardianWard && (
                        <button
                            type="button"
                            onClick={() =>
                                window.dispatchEvent(
                                    new CustomEvent('humoco:open-guardian-release', {
                                        detail: { ownerDid: contact.did },
                                    }),
                                )
                            }
                            className="px-2.5 py-1 rounded-lg text-[10px] font-black uppercase tracking-wider border bg-sky-50 hover:bg-sky-100 text-sky-800 border-sky-200 flex items-center gap-1 cursor-pointer transition-colors"
                        >
                            <UserCheck size={11} aria-hidden="true" />
                            {t('backup.addressBookOpenRelease')}
                        </button>
                    )}

                    <CreatorBalanceBadge balance={creatorBalance} />
                </div>

                {/* Plain-language connection status (readable on touch devices without hover) */}
                <div className="space-y-1.5 text-xs text-theme-secondary">
                    <div
                        data-testid="contact-view-mutual-status"
                        className="flex items-start gap-2"
                    >
                        {isMutual ? (
                            <>
                                <ArrowLeftRight
                                    size={14}
                                    className="text-emerald-600 shrink-0 mt-0.5"
                                    aria-hidden="true"
                                />
                                <span>
                                    <span className="font-semibold text-emerald-800">
                                        {t('contacts.mutualContactLabel', 'Gegenseitiger Kontakt')}:
                                    </span>{' '}
                                    {t(
                                        'contacts.mutualContactHint',
                                        'Ihr habt euch gegenseitig als Kontakt hinterlegt – Vertrauensinfos fließen in beide Richtungen.',
                                    )}
                                </span>
                            </>
                        ) : (
                            <>
                                <ArrowRight
                                    size={14}
                                    className="text-slate-400 shrink-0 mt-0.5"
                                    aria-hidden="true"
                                />
                                <span>
                                    <span className="font-semibold text-theme-secondary">
                                        {t('contacts.oneSidedContactLabel', 'Einseitiger Kontakt')}:
                                    </span>{' '}
                                    {t(
                                        'contacts.oneSidedContactHint',
                                        'Noch einseitig – diese Person hat dir (noch) keine Vertrauensliste mit deinem Kontakt geteilt.',
                                    )}
                                </span>
                            </>
                        )}
                    </div>

                    {peerListDateLabel && (
                        <div
                            data-testid="contact-view-peer-list-age"
                            className={`flex items-start gap-2 ${
                                isPeerListStale
                                    ? 'text-amber-800'
                                    : isPeerListInactive
                                      ? 'text-theme-secondary'
                                      : 'text-theme-light'
                            }`}
                        >
                            <Clock size={14} className="shrink-0 mt-0.5" aria-hidden="true" />
                            <span>
                                {t('contacts.peerListLastUpdated', {
                                    date: peerListDateLabel,
                                    defaultValue: `Stand: ${peerListDateLabel}`,
                                })}
                                {isPeerListInactive && (
                                    <>
                                        {' — '}
                                        {isPeerListStale
                                            ? t(
                                                  'contacts.peerListStaleHint',
                                                  'Dieser Kontakt hat seine Vertrauenseinstufungen seit über einem Jahr nicht mehr aktualisiert.',
                                              )
                                            : t(
                                                  'contacts.peerListInactiveHint',
                                                  'Seit über 3 Monaten keine aktualisierte Vertrauensliste erhalten (kann auch bedeuten: kein Online-Postfach oder ältere App-Version).',
                                              )}
                                    </>
                                )}
                            </span>
                        </div>
                    )}
                </div>

                {hasTags && (
                    <div className="flex flex-wrap gap-1.5">
                        {contact.tags.map((tag) => (
                            <span
                                key={tag}
                                className="flex items-center gap-1 px-2.5 py-1 bg-white border border-theme-subtle/70 rounded-lg text-[10px] uppercase tracking-wider font-bold text-theme-secondary"
                            >
                                <Tag size={10} className="text-theme-light" aria-hidden="true" />
                                {localizeContactTag(tag, t)}
                            </span>
                        ))}
                    </div>
                )}

                {trimmedNotes && (
                    <div className="p-3 bg-bg-app/60 border border-theme-subtle/70 rounded-xl space-y-1">
                        <p className="text-[10px] font-bold uppercase tracking-wider text-theme-light">
                            {t('contacts.notes')}
                        </p>
                        <p className="text-xs text-theme-secondary whitespace-pre-wrap break-words leading-relaxed">
                            {trimmedNotes}
                        </p>
                    </div>
                )}

                <Advanced>
                    <div className="p-3 bg-bg-app/60 border border-theme-subtle/70 rounded-xl space-y-2.5">
                        <div className="space-y-1">
                            <p className="text-[10px] font-bold uppercase tracking-wider text-theme-light">
                                {t('contacts.userId')}
                            </p>
                            <TechId value={contact.did} kind="did" compact />
                        </div>

                        {hasSyncs && (
                            <div className="space-y-1.5">
                                <p className="text-[10px] font-bold uppercase tracking-wider text-theme-light flex items-center gap-1">
                                    <Server size={11} aria-hidden="true" />
                                    {t('contacts.hasSync')}
                                </p>
                                <div className="flex flex-wrap gap-1.5">
                                    {contact.syncs!.map((syncEp, idx) => {
                                        const meta = getSyncEndpointBadgeMeta(syncEp, t);
                                        return (
                                            <span
                                                key={`${syncEp.writeUrl || syncEp.readUrl}-${idx}`}
                                                className={`px-2 py-0.5 rounded-md text-[10px] font-semibold border flex items-center gap-1 ${meta.badgeColor}`}
                                                title={meta.tooltip}
                                            >
                                                <span className={`w-1.5 h-1.5 rounded-full ${meta.dotColor}`} />
                                                <span className="font-mono">{meta.host}</span>
                                                <span className="opacity-75 font-normal">({meta.statusLabel})</span>
                                            </span>
                                        );
                                    })}
                                </div>
                            </div>
                        )}
                    </div>
                </Advanced>
            </div>
        </ModalShell>
    );
};
