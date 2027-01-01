// src/components/transfer/TransactionHistoryView.tsx
import { useTranslation } from 'react-i18next';
import { Info, FileSpreadsheet } from 'lucide-react';
import { contactService } from '../../services/contactService';
import { Button } from '../ui/Button';
import { PageLayout } from '../ui/PageLayout';
import { AlertBanner } from '../ui/AlertBanner';
import { SegmentedTabs } from '../ui/SegmentedTabs';
import ContactDialog from '../contacts/ContactDialog';
import { HistoryFilterBar } from './HistoryFilterBar';
import { TransactionHistoryRow } from './TransactionHistoryRow';
import { EventLogPanel } from './EventLogPanel';
import {
    useTransactionHistory,
    type TransactionHistoryTab,
} from './useTransactionHistory';
import type { Contact } from '../../types';

interface TransactionHistoryViewProps {
    initialExpandedId?: string;
    initialTab?: TransactionHistoryTab;
}

export function TransactionHistoryView({
    initialExpandedId,
    initialTab,
}: TransactionHistoryViewProps = {}) {
    const { t } = useTranslation();
    const state = useTransactionHistory(initialExpandedId, initialTab);

    return (
        <PageLayout
            onBack={state.goBack}
            actions={
                state.activeTab === 'payments' ? (
                    <Button
                        variant="secondary"
                        size="sm"
                        onClick={state.handleExportCsv}
                        className="gap-1.5"
                        title={t('history.exportCsv')}
                        aria-label={t('history.exportCsv')}
                        data-testid="history-export-csv-btn"
                        disabled={state.filteredHistory.length === 0}
                    >
                        <FileSpreadsheet size={15} />
                        <span className="hidden @[280px]:inline whitespace-nowrap">{t('history.exportCsv')}</span>
                    </Button>
                ) : undefined
            }
        >
            <div className="max-w-4xl mx-auto space-y-3">
                {state.exportSuccessMsg && (
                    <AlertBanner variant="success">{state.exportSuccessMsg}</AlertBanner>
                )}
                {state.exportErrorMsg && (
                    <AlertBanner variant="error">{state.exportErrorMsg}</AlertBanner>
                )}

                <SegmentedTabs<TransactionHistoryTab>
                    activeTab={state.activeTab}
                    onChange={state.setActiveTab}
                    hideWhenSingle
                    tabs={[
                        {
                            id: 'payments',
                            label: t('history.tabs.payments'),
                            testId: 'history-tab-payments',
                        },
                        {
                            id: 'events',
                            label: t('history.tabs.events'),
                            testId: 'history-tab-events',
                            advancedOnly: true,
                            badge:
                                !state.hasMoreEvents && state.lifecycleEvents.length > 0
                                    ? state.lifecycleEvents.length
                                    : undefined,
                            badgeTestId: 'history-events-badge',
                        },
                    ]}
                />

                {state.activeTab === 'payments' ? (
                    <>
                        <HistoryFilterBar
                            searchQuery={state.searchQuery}
                            onSearchChange={state.setSearchQuery}
                            directionFilter={state.directionFilter}
                            onDirectionChange={state.setDirectionFilter}
                            currencyFilter={state.currencyFilter}
                            onCurrencyChange={state.setCurrencyFilter}
                            periodFilter={state.periodFilter}
                            onPeriodChange={state.setPeriodFilter}
                            customFrom={state.customFrom}
                            onCustomFromChange={state.setCustomFrom}
                            customTo={state.customTo}
                            onCustomToChange={state.setCustomTo}
                            isInvalidDateRange={state.isInvalidDateRange}
                            onResetFilters={state.resetFilters}
                            availableCurrencies={state.availableCurrencies}
                            summaryData={state.summaryData}
                        />

                        {state.isLoading && (
                            <div className="text-center py-20 text-theme-light animate-pulse font-black uppercase tracking-[0.2em]">
                                {t('history.loading')}
                            </div>
                        )}

                        {state.error && (
                            <div className="p-8 text-center bg-rose-50 border border-rose-100 rounded-3xl text-rose-500 font-bold">
                                {state.error}
                            </div>
                        )}

                        {!state.isLoading && !state.error && (
                            <div className="space-y-2.5">
                                {state.filteredHistory.length > 0 ? (
                                    state.filteredHistory.map((record) => (
                                        <TransactionHistoryRow
                                            key={record.id}
                                            record={record}
                                            events={state.events}
                                            isExpanded={state.expandedId === record.id}
                                            isUnacknowledged={Boolean(
                                                record.bundleId &&
                                                    state.unacknowledgedPayments.includes(
                                                        record.bundleId,
                                                    ),
                                            )}
                                            pendingOutgoing={
                                                record.bundleId
                                                    ? state.pendingOutgoingByBundleId.get(
                                                          record.bundleId,
                                                      )
                                                    : undefined
                                            }
                                            isConfirmingOffline={
                                                Boolean(record.bundleId) &&
                                                state.isConfirmingOfflineId === record.bundleId
                                            }
                                            offlineConfirmFeedback={
                                                record.bundleId
                                                    ? state.offlineConfirmFeedback[record.bundleId]
                                                    : undefined
                                            }
                                            onConfirmOfflineReceived={
                                                state.handleConfirmOfflineReceived
                                            }
                                            isSavingBundle={state.isSavingBundle === record.id}
                                            bundleFeedback={state.bundleFeedback[record.id]}
                                            isRedepositing={
                                                Boolean(record.bundleId) &&
                                                state.isRedepositingId === record.bundleId
                                            }
                                            canRedeposit={state.canRedepositRecord(
                                                record,
                                                Boolean(
                                                    record.bundleId &&
                                                        state.unacknowledgedPayments.includes(
                                                            record.bundleId,
                                                        ),
                                                ),
                                            )}
                                            redepositFeedback={
                                                record.bundleId
                                                    ? state.redepositFeedback[record.bundleId]
                                                    : undefined
                                            }
                                            resolveIdentity={state.resolveIdentity}
                                            isKnownContact={state.isKnownContact}
                                            onToggleExpand={(id) =>
                                                state.setExpandedId((prev) =>
                                                    prev === id ? null : id,
                                                )
                                            }
                                            onSaveBundle={state.handleSaveBundle}
                                            onRedeposit={state.handleRedeposit}
                                            onOpenContactDialog={state.setContactModalData}
                                            onOpenContact={(did) =>
                                                state.navigate({
                                                    view: 'address_book',
                                                    initialViewContactDid: did,
                                                    previousView: {
                                                        view: 'transaction_history',
                                                        initialExpandedId: record.id,
                                                    },
                                                })
                                            }
                                            onOpenVoucher={(voucherId) =>
                                                state.navigate({
                                                    view: 'voucher_details',
                                                    voucherId,
                                                    previousView: {
                                                        view: 'transaction_history',
                                                        initialExpandedId: record.id,
                                                    },
                                                })
                                            }
                                        />
                                    ))
                                ) : (
                                    <div className="text-center py-14 px-6 bg-white/40 backdrop-blur-sm border border-dashed border-theme-subtle rounded-3xl space-y-3">
                                        <div className="inline-flex items-center justify-center h-14 w-14 rounded-full bg-theme-subtle/20 text-theme-light">
                                            <Info size={28} />
                                        </div>
                                        <p className="text-theme-secondary font-bold text-sm">
                                            {state.history.length > 0
                                                ? t('history.noMatchingTx')
                                                : t(
                                                      'history.emptyTitle',
                                                      'Noch keine Zahlungen vorhanden',
                                                  )}
                                        </p>
                                        <p className="text-xs text-theme-light">
                                            {state.history.length > 0
                                                ? t('history.adjustFilter')
                                                : t(
                                                      'history.emptyDesc',
                                                      'Sobald du Gutscheine sendest oder empfängst, erscheinen deine Belege hier.',
                                                  )}
                                        </p>
                                        <div className="flex flex-wrap items-center justify-center gap-2 pt-2">
                                            {state.history.length > 0 ? (
                                                <Button
                                                    variant="outline"
                                                    size="sm"
                                                    onClick={state.resetFilters}
                                                >
                                                    {t('voucher.filter.reset')}
                                                </Button>
                                            ) : (
                                                <>
                                                    <Button
                                                        variant="primary"
                                                        size="sm"
                                                        onClick={() =>
                                                            state.navigate({
                                                                view: 'create_voucher',
                                                                previousView: {
                                                                    view: 'transaction_history',
                                                                },
                                                            })
                                                        }
                                                    >
                                                        {t('voucher.create')}
                                                    </Button>
                                                    <Button
                                                        variant="outline"
                                                        size="sm"
                                                        onClick={() =>
                                                            state.navigate({
                                                                view: 'receive_bundle',
                                                            })
                                                        }
                                                    >
                                                        {t('transfer.receive')}
                                                    </Button>
                                                </>
                                            )}
                                        </div>
                                    </div>
                                )}
                            </div>
                        )}
                    </>
                ) : state.isLoading ? (
                    <div className="text-center py-20 text-theme-light animate-pulse font-black uppercase tracking-[0.2em]">
                        {t('history.loading')}
                    </div>
                ) : (
                    <EventLogPanel
                        events={state.visibleEvents}
                        showTransfers={state.showTransfersInEventLog}
                        onToggleShowTransfers={state.setShowTransfersInEventLog}
                        eventsError={state.eventsError}
                        hasMoreEvents={state.hasMoreEvents}
                        isLoadingMoreEvents={state.isLoadingMoreEvents}
                        loadMoreError={state.loadMoreError}
                        onLoadMore={() => {
                            void state.loadMoreEvents();
                        }}
                        resolveIdentity={state.resolveIdentity}
                        onNavigate={state.navigate}
                    />
                )}
            </div>

            {state.contactModalData && (
                <ContactDialog
                    isOpen={true}
                    initialDid={state.contactModalData.did}
                    initialProfile={
                        state.contactModalData.name
                            ? { firstName: state.contactModalData.name }
                            : null
                    }
                    onClose={() => state.setContactModalData(null)}
                    onSave={async (contact: Contact) => {
                        await state.protectAction(async (pwd) => {
                            await contactService.saveContact(contact, pwd || undefined);
                        });
                        await state.refreshContacts();
                        state.setContactModalData(null);
                    }}
                />
            )}
        </PageLayout>
    );
}
