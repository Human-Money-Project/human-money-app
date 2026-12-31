// src/components/contacts/AddressBook.tsx
import React, { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Banknote, Building2, ChevronDown, ChevronRight, Edit3, MessageSquare, Search, Unlink, UserPlus, Users, X } from 'lucide-react';
import { useOptionalNavigation } from '../../context/NavigationContext';
import { useOptionalSession } from '../../context/SessionContext';
import { postService } from '../../services/postService';
import type { Contact } from '../../types';
import {
    formatGroupedContactName,
    getContactGroupMembers,
    groupContactsForDisplay,
    resolveContactAccountSuffix,
} from '../../utils/contactGrouping';
import { getEligibleContactPostSyncs, hasContactPostSync } from '../../utils/syncCapability';
import { isExactSameUserId } from '../../utils/userIdHelper';
import { PageLayout } from '../ui/PageLayout';
import { Button } from '../ui/Button';
import { ConfirmationModal } from '../ui/ConfirmationModal';
import { AlertBanner } from '../ui/AlertBanner';
import { PageEmptyState, PageLoadingState } from '../ui/PageState';
import { SearchFilterBar } from '../ui/SearchFilterBar';
import { SegmentedTabs } from '../ui/SegmentedTabs';
import { UserAvatar } from '../ui/UserAvatar';
import { QuickContactModal } from '../profile/QuickContactModal';
import { WotNetworkOptionsPanel } from '../wot/WotNetworkOptionsPanel';
import { WotNetworkPill } from '../wot/WotTrustCircleCard';
import { checkAndRecordReachableMilestone } from '../../utils/wotMilestones';
import { ComposeMessageModal } from '../messages/ComposeMessageModal';
import { localizeContactTag } from './contactTagUtils';
import ContactDialog from './ContactDialog';
import { ContactGroupModal } from './ContactGroupModal';
import { ContactViewDialog } from './ContactViewDialog';
import { AddContactModal } from './AddContactModal';
import { ContactListItem, TRUST_BADGE_STYLES } from './ContactListItem';
import { PendingHandshakesList } from './PendingHandshakesList';
import { WotProvidersGrid } from './WotProvidersGrid';
import { WotSyncActionsBar, WotTrustPackageModals } from './WotSyncActionsBar';
import { useAddressBook } from './useAddressBook';
import { useCreatorBalances } from '../../hooks/useCreatorBalances';

export interface AddressBookProps {
    onBack?: () => void;
    initialSearchQuery?: string;
    initialOpenAddModal?: boolean;
    initialContactPayload?: string;
    initialViewContactDid?: string;
}

const AddressBook: React.FC<AddressBookProps> = ({
    onBack,
    initialSearchQuery,
    initialOpenAddModal,
    initialContactPayload,
    initialViewContactDid,
}) => {
    const { t } = useTranslation();
    const navigation = useOptionalNavigation();
    const session = useOptionalSession();
    const milestoneProfileKey = session?.folderName || session?.profileName || 'default';
    const { getActiveBalanceForDid } = useCreatorBalances();
    const [composeContact, setComposeContact] = useState<Contact | null>(null);
    const [groupingContact, setGroupingContact] = useState<Contact | null>(null);
    const [unlinkRequest, setUnlinkRequest] = useState<Contact | null>(null);
    const unlinkReturnToViewRef = useRef(false);
    const [expandedGroupIds, setExpandedGroupIds] = useState<Set<string>>(() => new Set());
    const [renamingGroupId, setRenamingGroupId] = useState<string | null>(null);
    const [renamingGroupName, setRenamingGroupName] = useState('');
    const [reachedMilestone, setReachedMilestone] = useState<number | null>(null);
    const mountedRef = useRef(true);
    const messageOpenSeqRef = useRef(0);
    const state = useAddressBook({
        initialSearchQuery,
        initialOpenAddModal,
        initialContactPayload,
        initialViewContactDid,
    });

    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
        };
    }, []);

    useEffect(() => {
        const reachable = state.wotSummary?.reachableNetworkCount ?? 0;
        if (reachable < 10) return;
        const milestone = checkAndRecordReachableMilestone(milestoneProfileKey, reachable);
        if (milestone !== null) {
            setReachedMilestone(milestone);
        }
    }, [milestoneProfileKey, state.wotSummary?.reachableNetworkCount]);

    const handleMessageContact = async (contact: Contact) => {
        const seq = ++messageOpenSeqRef.current;
        state.closeContactDialog();
        try {
            if (typeof postService?.getPostInboxSummary === 'function') {
                const summary = await postService.getPostInboxSummary();
                if (!mountedRef.current || seq !== messageOpenSeqRef.current) return;
                const existing = summary?.messageThreads?.find(
                    (thread) =>
                        thread.context.kind === 'direct' &&
                        (thread.counterpartyDid === contact.did ||
                            isExactSameUserId(thread.counterpartyDid, contact.did)),
                );
                if (existing) {
                    navigation?.navigate({ view: 'messages', initialThreadId: existing.threadId });
                    return;
                }
            }
        } catch {
            // Fall through to ComposeMessageModal if inbox check fails
        }
        if (!mountedRef.current || seq !== messageOpenSeqRef.current) return;
        setComposeContact(contact);
    };

    const tagFiltersSlot = (
        <div className="flex flex-wrap items-center gap-2 pb-1 px-1 max-w-full">
            <button
                type="button"
                onClick={() => state.setSelectedTag(null)}
                className={`px-4 py-2.5 rounded-xl text-[10px] font-black uppercase tracking-widest transition-all whitespace-nowrap border ${
                    !state.selectedTag
                        ? 'bg-theme-secondary border-theme-secondary text-white shadow-lg shadow-theme-secondary/20'
                        : 'bg-white border-theme-subtle text-theme-light hover:border-theme-primary/30'
                }`}
            >
                {t('contacts.filterAll')}
            </button>
            {state.allTags.map((tag) => (
                <button
                    key={tag}
                    type="button"
                    onClick={() => state.setSelectedTag(tag)}
                    className={`px-4 py-2.5 rounded-xl text-[10px] font-black uppercase tracking-widest transition-all whitespace-nowrap border ${
                        state.selectedTag === tag
                            ? 'bg-theme-secondary border-theme-secondary text-white shadow-lg shadow-theme-secondary/20'
                            : 'bg-white border-theme-subtle text-theme-light hover:border-theme-primary/30'
                    }`}
                >
                    {localizeContactTag(tag, t)}
                </button>
            ))}
        </div>
    );

    const contactsSection = (
        <>
            <SearchFilterBar
                value={state.searchQuery}
                onChange={state.setSearchQuery}
                placeholder={t('contacts.searchPlaceholder')}
                clearLabel={t('contacts.clearSearch')}
                inputClassName="bg-white/50 backdrop-blur-sm py-4 font-medium"
                rightSlot={tagFiltersSlot}
            />

            {state.isLoading ? (
                <PageLoadingState message={t('contacts.loading')} />
            ) : state.contacts.length === 0 ? (
                <PageEmptyState
                    icon={<Users size={32} />}
                    title={t('contacts.emptyNoContactsTitle', 'Noch keine Kontakte')}
                    description={t(
                        'contacts.emptyNoContactsDesc',
                        'Noch keine Kontakte. Füge die erste Person hinzu, der du vertraust.',
                    )}
                    action={
                        <Button onClick={state.openEmptyAddModal} className="gap-2">
                            <UserPlus size={18} />
                            <span>{t('contacts.addContact', 'Kontakt hinzufügen')}</span>
                        </Button>
                    }
                />
            ) : state.filteredContacts.length === 0 ? (
                <PageEmptyState
                    icon={<Search size={32} />}
                    title={t('contacts.emptyNoMatchesTitle', 'Keine Treffer')}
                    description={
                        state.searchQuery
                            ? t('contacts.emptyNoMatchesDesc', {
                                  query: state.searchQuery,
                                  defaultValue: `Keine Treffer für „${state.searchQuery}“.`,
                              })
                            : t('contacts.emptyNoMatchesFilterDesc', 'Keine Kontakte für diesen Filter gefunden.')
                    }
                    action={
                        <Button
                            variant="secondary"
                            onClick={() => {
                                state.setSearchQuery('');
                                state.setSelectedTag(null);
                            }}
                            className="gap-2"
                        >
                            <X size={18} />
                            <span>{t('contacts.resetFilterBtn', 'Filter zurücksetzen')}</span>
                        </Button>
                    }
                />
            ) : (
                <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-6">
                    {groupContactsForDisplay(state.filteredContacts, state.contacts).map((row) => {
                        if (row.kind === 'single') {
                            const contact = row.contact;
                            return (
                                <ContactListItem
                                    key={contact.did}
                                    contact={contact}
                                    isGuardian={state.isGuardianFor(contact.did)}
                                    isGuardianWard={state.isWardFor(contact.did)}
                                    knownCard={state.findKnownCardForContact(contact.did)}
                                    creatorBalance={getActiveBalanceForDid(contact.did)}
                                    onOpenCard={state.navigation ? state.handleOpenContactCard : undefined}
                                    onMessageContact={handleMessageContact}
                                    onPayContact={
                                        state.navigation
                                            ? (c) =>
                                                  state.navigation!.navigate({
                                                      view: 'send_vouchers',
                                                      initialRecipientId: c.did,
                                                  })
                                            : undefined
                                    }
                                    onView={state.openViewContactDialog}
                                    onEdit={state.openEditContactDialog}
                                    onDelete={state.setDeleteRequest}
                                />
                            );
                        }

                        const isFilterActive = Boolean(state.searchQuery.trim() || state.selectedTag);
                        const isExpanded = isFilterActive || expandedGroupIds.has(row.groupId);
                        const isPartialMatch = row.visibleMembers.length < row.allMembers.length;
                        const isRenaming = renamingGroupId === row.groupId;

                        const toggleExpand = () => {
                            setExpandedGroupIds((prev) => {
                                const next = new Set(prev);
                                if (next.has(row.groupId)) {
                                    next.delete(row.groupId);
                                } else {
                                    next.add(row.groupId);
                                }
                                return next;
                            });
                        };

                        return (
                            <div
                                key={`group-${row.groupId}`}
                                data-testid={`contact-group-${row.groupId}`}
                                className="rounded-2xl border border-theme-subtle bg-white shadow-sm overflow-hidden flex flex-col"
                            >
                                <div className="p-4 flex items-center gap-3 bg-theme-primary/5 border-b border-theme-subtle/60">
                                    <button
                                        type="button"
                                        data-testid={`contact-group-toggle-${row.groupId}`}
                                        aria-expanded={isExpanded}
                                        onClick={toggleExpand}
                                        className="flex items-center gap-3 min-w-0 flex-1 text-left cursor-pointer"
                                    >
                                        {isExpanded ? (
                                            <ChevronDown size={16} className="shrink-0 text-theme-light" />
                                        ) : (
                                            <ChevronRight size={16} className="shrink-0 text-theme-light" />
                                        )}
                                        <UserAvatar
                                            size={36}
                                            rounded="xl"
                                            pictureUrl={row.allMembers.find((m) => m.profile.pictureUrl)?.profile.pictureUrl}
                                            name={row.groupName}
                                        />
                                        <div className="min-w-0 flex-1">
                                            <p className="font-black text-sm text-theme-primary truncate">
                                                {row.groupName}
                                            </p>
                                            <p className="text-[11px] font-bold text-theme-light">
                                                {isPartialMatch
                                                    ? t('contacts.groupPartialMatchCount', {
                                                          visible: row.visibleMembers.length,
                                                          total: row.allMembers.length,
                                                          defaultValue: `${row.visibleMembers.length} von ${row.allMembers.length} Konten`,
                                                      })
                                                    : t('contacts.groupAccountCount', {
                                                          count: row.allMembers.length,
                                                          defaultValue: `${row.allMembers.length} Konten`,
                                                      })}
                                            </p>
                                        </div>
                                    </button>
                                    <button
                                        type="button"
                                        data-testid={`contact-group-rename-${row.groupId}`}
                                        title={t('contacts.groupRenameBtn', 'Gruppennamen ändern')}
                                        aria-label={t('contacts.groupRenameBtn', 'Gruppennamen ändern')}
                                        onClick={() => {
                                            setRenamingGroupId(row.groupId);
                                            setRenamingGroupName(row.groupName);
                                        }}
                                        className="p-1.5 rounded-lg text-theme-light hover:text-theme-primary hover:bg-white transition-colors cursor-pointer shrink-0"
                                    >
                                        <Edit3 size={14} />
                                    </button>
                                </div>

                                {isRenaming && (
                                    <form
                                        className="p-3 bg-white border-b border-theme-subtle/60 flex items-center gap-2"
                                        onSubmit={(e) => {
                                            e.preventDefault();
                                            void state
                                                .handleRenameGroup(row.groupId, renamingGroupName)
                                                .then((ok) => {
                                                    if (ok) setRenamingGroupId(null);
                                                });
                                        }}
                                    >
                                        <input
                                            type="text"
                                            data-testid={`contact-group-rename-input-${row.groupId}`}
                                            value={renamingGroupName}
                                            onChange={(e) => setRenamingGroupName(e.target.value)}
                                            className="flex-1 min-w-0 bg-white border border-theme-subtle rounded-lg px-2.5 py-1.5 text-xs text-theme-secondary focus:outline-none focus:ring-2 focus:ring-theme-primary/20"
                                            maxLength={64}
                                            autoFocus
                                        />
                                        <Button type="submit" size="sm" data-testid={`contact-group-rename-save-${row.groupId}`}>
                                            {t('common.save', 'Speichern')}
                                        </Button>
                                        <Button
                                            type="button"
                                            variant="outline"
                                            size="sm"
                                            onClick={() => setRenamingGroupId(null)}
                                        >
                                            {t('common.cancel', 'Abbrechen')}
                                        </Button>
                                    </form>
                                )}

                                {isExpanded && (
                                    <div className="divide-y divide-theme-subtle/50">
                                        {row.visibleMembers.map((member) => {
                                            const suffix = resolveContactAccountSuffix(
                                                member,
                                                row.allMembers,
                                                row.groupName,
                                            );
                                            const trustBadge =
                                                member.trustLevel !== null && member.trustLevel !== undefined
                                                    ? TRUST_BADGE_STYLES[member.trustLevel]
                                                    : undefined;
                                            const canMessage = hasContactPostSync(member);
                                            return (
                                                <div
                                                    key={member.did}
                                                    data-testid={`contact-group-member-${member.did}`}
                                                    className="p-3 flex items-center justify-between gap-2 hover:bg-theme-subtle/15 transition-colors"
                                                >
                                                    <button
                                                        type="button"
                                                        onClick={() => state.openViewContactDialog(member)}
                                                        className="min-w-0 flex-1 text-left cursor-pointer"
                                                    >
                                                        <p className="text-sm font-bold text-theme-secondary truncate">
                                                            {suffix}
                                                        </p>
                                                        <div className="flex flex-wrap items-center gap-1.5 mt-0.5">
                                                            {trustBadge && (
                                                                <span
                                                                    className={`px-1.5 py-0.5 rounded text-[9px] font-black uppercase tracking-wider border ${trustBadge.style}`}
                                                                >
                                                                    {t(trustBadge.key)}
                                                                </span>
                                                            )}
                                                        </div>
                                                    </button>
                                                    <div className="flex items-center gap-1 shrink-0">
                                                        {state.navigation && (
                                                            <button
                                                                type="button"
                                                                title={t('contacts.payContact')}
                                                                aria-label={t('contacts.payContact')}
                                                                onClick={() =>
                                                                    state.navigation!.navigate({
                                                                        view: 'send_vouchers',
                                                                        initialRecipientId: member.did,
                                                                    })
                                                                }
                                                                className="p-1.5 rounded-lg text-theme-light hover:text-theme-primary hover:bg-theme-primary/10 transition-colors cursor-pointer"
                                                            >
                                                                <Banknote size={15} />
                                                            </button>
                                                        )}
                                                        {canMessage && (
                                                            <button
                                                                type="button"
                                                                title={t('messages.writeMessageBtn', 'Nachricht senden')}
                                                                aria-label={t('messages.writeMessageBtn', 'Nachricht senden')}
                                                                onClick={() => void handleMessageContact(member)}
                                                                className="p-1.5 rounded-lg text-theme-light hover:text-theme-primary hover:bg-theme-primary/10 transition-colors cursor-pointer"
                                                            >
                                                                <MessageSquare size={15} />
                                                            </button>
                                                        )}
                                                        <button
                                                            type="button"
                                                            data-testid={`contact-group-unlink-${member.did}`}
                                                            title={t('contacts.unlinkActionBtn', 'Lösen')}
                                                            aria-label={t('contacts.unlinkActionBtn', 'Lösen')}
                                                            onClick={() => {
                                                                unlinkReturnToViewRef.current = false;
                                                                setUnlinkRequest(member);
                                                            }}
                                                            className="p-1.5 rounded-lg text-theme-light hover:text-amber-700 hover:bg-amber-50 transition-colors cursor-pointer"
                                                        >
                                                            <Unlink size={14} />
                                                        </button>
                                                    </div>
                                                </div>
                                            );
                                        })}
                                    </div>
                                )}
                            </div>
                        );
                    })}
                </div>
            )}
        </>
    );

    const providersSection = (
        <WotProvidersGrid
            providers={state.providers}
            refreshingProviderDid={state.refreshingProviderDid}
            onRefreshProvider={state.handleRefreshProvider}
            onDeleteProvider={state.setDeleteProviderRequest}
            onSetProviderTrust={state.handleSetProviderTrust}
        />
    );

    return (
        <PageLayout
            onBack={onBack || state.navigation?.goBack}
            maxWidth="6xl"
            optionsPanel={
                state.isNetworkOptionsOpen ? (
                    <WotNetworkOptionsPanel
                        wotSummary={state.wotSummary}
                        currentMaxHops={state.currentMaxHops}
                        isUpdatingHops={state.isUpdatingHops}
                        hasSyncService={state.hasSyncService}
                        protectAction={state.protectAction}
                        onSelectMaxHops={state.handleSetMaxHops}
                        onRefreshWot={() => {
                            void state.loadContacts();
                        }}
                        onOpenTrustListModal={() => state.setIsTrustListModalOpen(true)}
                        onNavigateToSyncSettings={state.handleNavigateToSyncSettings}
                        onClose={() => state.setIsNetworkOptionsOpen(false)}
                    />
                ) : null
            }
            actions={
                <div className="flex items-center gap-1.5 sm:gap-2">
                    <WotNetworkPill
                        wotSummary={state.wotSummary}
                        contactsCount={state.contacts.length}
                        onOpen={() =>
                            navigation?.navigate({
                                view: 'network_atlas',
                                previousView: { view: 'address_book' },
                            })
                        }
                    />
                    <Button
                        size="sm"
                        onClick={state.openEmptyAddModal}
                        className="gap-1.5"
                        title={t('contacts.addContact')}
                        aria-label={t('contacts.addContact')}
                    >
                        <UserPlus size={16} />
                        <span className="hidden @[375px]:inline whitespace-nowrap">{t('contacts.addContact')}</span>
                    </Button>
                </div>
            }
            menuActions={
                <WotSyncActionsBar
                    isSyncingServices={state.isSyncingServices}
                    isCoolingDown={state.isCoolingDown}
                    cooldownSeconds={state.cooldownSeconds}
                    isNetworkOptionsOpen={state.isNetworkOptionsOpen}
                    onSyncServices={state.handleSyncServices}
                    onToggleNetworkOptions={() => state.setIsNetworkOptionsOpen((prev) => !prev)}
                />
            }
            menuBusy={state.isSyncingServices}
            menuActive={state.isNetworkOptionsOpen}
        >
            <div className="space-y-8">
                {reachedMilestone !== null && (
                    <AlertBanner
                        variant="success"
                        onDismiss={() => setReachedMilestone(null)}
                        action={
                            navigation ? (
                                <Button
                                    type="button"
                                    size="xs"
                                    variant="secondary"
                                    onClick={() => {
                                        setReachedMilestone(null);
                                        navigation.navigate({
                                            view: 'network_atlas',
                                            previousView: { view: 'address_book' },
                                        });
                                    }}
                                >
                                    {t('wotAtlas.milestoneView', 'Ansehen')}
                                </Button>
                            ) : undefined
                        }
                    >
                        {t('wotAtlas.milestoneReached', {
                            count: reachedMilestone,
                            defaultValue: `Dein Vertrauensnetz erreicht jetzt ${reachedMilestone} Menschen.`,
                        })}
                    </AlertBanner>
                )}

                {state.feedbackMsg && (
                    <AlertBanner
                        variant={state.feedbackMsg.type}
                        onDismiss={() => state.setFeedbackMsg(null)}
                        action={
                            state.feedbackMsg.action ? (
                                <Button
                                    type="button"
                                    size="xs"
                                    variant="secondary"
                                    onClick={state.feedbackMsg.action.onClick}
                                    className="shrink-0 bg-white/80 hover:bg-white text-theme-primary font-bold shadow-xs border-amber-300/60"
                                >
                                    {state.feedbackMsg.action.label}
                                </Button>
                            ) : undefined
                        }
                    >
                        {state.feedbackMsg.message}
                    </AlertBanner>
                )}

                <PendingHandshakesList
                    pendingHandshakes={state.pendingHandshakes}
                    isExpanded={state.isHandshakesExpanded}
                    onToggleExpanded={() => state.setIsHandshakesExpanded(!state.isHandshakesExpanded)}
                    acceptedLevels={state.handshakeAcceptedLevels}
                    onLevelChange={(msgId, lvl) =>
                        state.setHandshakeAcceptedLevels((prev) => ({ ...prev, [msgId]: lvl }))
                    }
                    returnFlags={state.handshakeReturnFlags}
                    onReturnFlagChange={(msgId, checked) =>
                        state.setHandshakeReturnFlags((prev) => ({ ...prev, [msgId]: checked }))
                    }
                    isAcceptingHandshake={state.isAcceptingHandshake}
                    onAcceptHandshake={state.handleAcceptHandshake}
                    onDismissHandshake={state.handleDismissHandshake}
                />

                {state.providers.length > 0 && (
                    <div className="flex justify-start">
                        <SegmentedTabs
                            tabs={[
                                {
                                    id: 'contacts',
                                    label: `${t('contacts.tabPersonalContacts')} (${state.contacts.length})`,
                                    icon: <Users size={16} />,
                                },
                                {
                                    id: 'providers',
                                    label: `${t('contacts.tabProviders')} (${state.providers.length})`,
                                    icon: <Building2 size={16} />,
                                },
                            ]}
                            activeTab={state.activeTab}
                            onChange={(id) => state.setActiveTab(id as 'contacts' | 'providers')}
                        />
                    </div>
                )}

                {state.activeTab === 'providers' && state.providers.length > 0
                    ? providersSection
                    : contactsSection}
            </div>

            <AddContactModal
                isOpen={state.isAddContactModalOpen}
                onClose={() => state.setIsAddContactModalOpen(false)}
                onOpenManualAdd={(initialDid, initialProfile, initialSyncUrls, initialSyncs) => {
                    state.openContactImport(
                        initialDid,
                        initialProfile,
                        initialSyncUrls,
                        initialSyncs,
                    );
                }}
                onContactAdded={state.loadContacts}
                onSuccess={(msg) => state.setFeedbackMsg({ type: 'success', message: msg })}
                onError={(msg) => state.setFeedbackMsg({ type: 'error', message: msg })}
            />

            <QuickContactModal
                isOpen={state.isQuickContactModalOpen}
                onClose={() => state.setIsQuickContactModalOpen(false)}
                onNavigate={state.navigation?.navigate}
            />

            <WotTrustPackageModals
                wotSummary={state.wotSummary}
                isTrustListModalOpen={state.isTrustListModalOpen}
                onCloseTrustListModal={() => state.setIsTrustListModalOpen(false)}
                onImportWot={state.handleImportWot}
                onOpenExportModal={() => {
                    state.setExportMode((state.wotSummary?.ratedContactsCount ?? 0) > 0 ? 'contacts' : 'password');
                    state.setExportPassword('');
                    state.setIsExportModalOpen(true);
                }}
                isExportModalOpen={state.isExportModalOpen}
                onCloseExportModal={() => {
                    state.setIsExportModalOpen(false);
                    state.setExportPassword('');
                }}
                exportMode={state.exportMode}
                onExportModeChange={state.setExportMode}
                exportPassword={state.exportPassword}
                onExportPasswordChange={state.setExportPassword}
                isExporting={state.isExporting}
                onConfirmExport={state.handleExportOpenWot}
                isWotPasswordModalOpen={state.isWotPasswordModalOpen}
                onCloseWotPasswordModal={() => {
                    state.setIsWotPasswordModalOpen(false);
                    state.setWotContainerPassword('');
                    state.setWotPasswordError(null);
                    state.setPendingWotImportBytes(null);
                }}
                wotContainerPassword={state.wotContainerPassword}
                onWotContainerPasswordChange={(val) => {
                    state.setWotContainerPassword(val);
                    state.setWotPasswordError(null);
                }}
                wotPasswordError={state.wotPasswordError}
                isImportingWot={state.isImportingWot}
                onConfirmEncryptedImport={() => {
                    if (state.pendingWotImportBytes) {
                        void state.executeImportWot(state.pendingWotImportBytes, state.wotContainerPassword);
                    }
                }}
            />

            <ContactViewDialog
                contact={state.viewingContact}
                isGuardian={state.viewingContact ? state.isGuardianFor(state.viewingContact.did) : false}
                isGuardianWard={state.viewingContact ? state.isWardFor(state.viewingContact.did) : false}
                knownCard={
                    state.viewingContact
                        ? state.findKnownCardForContact(state.viewingContact.did)
                        : undefined
                }
                creatorBalance={
                    state.viewingContact
                        ? getActiveBalanceForDid(state.viewingContact.did)
                        : undefined
                }
                onClose={state.closeViewContactDialog}
                onEdit={state.switchViewToEdit}
                onDelete={(did) => {
                    state.closeViewContactDialog();
                    state.setDeleteRequest(did);
                }}
                onMessageContact={(c) => {
                    state.closeViewContactDialog();
                    void handleMessageContact(c);
                }}
                onPayContact={
                    state.navigation
                        ? (c) =>
                              state.navigation!.navigate({
                                  view: 'send_vouchers',
                                  initialRecipientId: c.did,
                              })
                        : undefined
                }
                onOpenCard={state.navigation ? state.handleOpenContactCard : undefined}
                allContacts={state.contacts}
                onSelectContact={state.openViewContactDialog}
                onGroupContact={(c) => {
                    state.closeViewContactDialog();
                    setGroupingContact(c);
                }}
                onUnlinkContact={(c) => {
                    unlinkReturnToViewRef.current = true;
                    state.closeViewContactDialog();
                    setUnlinkRequest(c);
                }}
            />

            <ContactGroupModal
                isOpen={Boolean(groupingContact)}
                sourceContact={groupingContact}
                allContacts={state.contacts}
                onClose={() => setGroupingContact(null)}
                onConfirm={state.handleLinkContacts}
            />

            <ContactDialog
                isOpen={state.isDialogOpen}
                onClose={state.closeContactDialog}
                onSave={state.handleSaveContact}
                existingContact={state.editingContact}
                initialDid={state.initialAddDid}
                initialProfile={state.initialAddProfile}
                initialSyncUrls={state.initialAddSyncUrls}
                initialSyncs={state.initialAddSyncs}
                mergedSyncCount={state.mergedSyncCountFromScan}
                onMessageContact={handleMessageContact}
            />

            {composeContact && (
                <ComposeMessageModal
                    isOpen={Boolean(composeContact)}
                    onClose={() => setComposeContact(null)}
                    recipientDid={composeContact.did}
                    recipientName={formatGroupedContactName(
                        composeContact,
                        state.contacts,
                        composeContact.did,
                    )}
                    recipientSyncs={getEligibleContactPostSyncs(composeContact.syncs)}
                    context={{ kind: 'direct' }}
                    hasReachableSync={hasContactPostSync(composeContact)}
                    onSent={(thread) => {
                        setComposeContact(null);
                        navigation?.navigate({ view: 'messages', initialThreadId: thread.threadId });
                    }}
                />
            )}

            <ConfirmationModal
                isOpen={Boolean(unlinkRequest)}
                title={t('contacts.unlinkConfirmTitle', 'Konto aus Gruppe lösen?')}
                description={(() => {
                    if (!unlinkRequest) return '';
                    const name = formatGroupedContactName(
                        unlinkRequest,
                        state.contacts,
                        unlinkRequest.did,
                    );
                    const memberCount = unlinkRequest.groupId
                        ? getContactGroupMembers(state.contacts, unlinkRequest.groupId).length
                        : 0;
                    if (memberCount === 2) {
                        return t('contacts.unlinkConfirmDissolveDesc', {
                            name,
                            defaultValue: `„${name}“ wird wieder als eigener Eintrag angezeigt. Da nur 2 Konten in dieser Gruppe sind, wird die Gruppe dabei aufgelöst. Vertrauen, Verlauf und Etiketten bleiben erhalten.`,
                        });
                    }
                    return t('contacts.unlinkConfirmDesc', {
                        name,
                        defaultValue: `„${name}“ wird wieder als eigener Eintrag angezeigt. Vertrauen, Verlauf und Etikett bleiben erhalten.`,
                    });
                })()}
                confirmText={t('contacts.unlinkActionBtn', 'Lösen')}
                confirmVariant="primary"
                onConfirm={() => {
                    if (!unlinkRequest) return;
                    const did = unlinkRequest.did;
                    unlinkReturnToViewRef.current = false;
                    setUnlinkRequest(null);
                    void state.handleUnlinkContact(did);
                }}
                onCancel={() => {
                    const returnContact = unlinkReturnToViewRef.current ? unlinkRequest : null;
                    unlinkReturnToViewRef.current = false;
                    setUnlinkRequest(null);
                    if (returnContact) {
                        state.openViewContactDialog(returnContact);
                    }
                }}
            />

            <ConfirmationModal
                isOpen={!!state.deleteRequest}
                title={t('contacts.deleteTitle')}
                description={t('contacts.deleteDescription')}
                confirmText={t('contacts.deleteConfirmButton')}
                confirmVariant="danger"
                onConfirm={state.handleDeleteContact}
                onCancel={() => state.setDeleteRequest(null)}
            />

            <ConfirmationModal
                isOpen={!!state.deleteProviderRequest}
                title={t('contacts.deleteProviderTitle')}
                description={t('contacts.deleteProviderDesc', { name: state.deleteProviderRequest?.name })}
                confirmText={t('contacts.deleteConfirmButton')}
                confirmVariant="danger"
                onConfirm={state.handleDeleteProvider}
                onCancel={() => state.setDeleteProviderRequest(null)}
            />
        </PageLayout>
    );
};

export default AddressBook;
