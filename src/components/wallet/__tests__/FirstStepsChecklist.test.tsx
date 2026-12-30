import { render, screen, fireEvent } from '@testing-library/react';
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { FirstStepsChecklist, clearFirstStepsDismissed } from '../FirstStepsChecklist';
import {
    OPEN_PROFILE_EDITOR_EVENT,
    OPEN_QUICK_CONTACT_EVENT,
    OPEN_SETUP_CHECKLIST_EVENT,
} from '../../../utils/syncEvents';

const mockNavigate = vi.fn();

vi.mock('../../../context/NavigationContext', () => ({
    useNavigation: () => ({
        navigate: mockNavigate,
    }),
}));

const translations: Record<string, string> = {
    'dashboard.stepsProgress': '{{completed}} von {{total}} erledigt',
    'dashboard.setupChecklist.starterSyncBackupHint':
        'Das öffentliche Starthilfe-Postfach löscht ungenutzte Sicherungen nach {{days}} Tagen – ergänze für dauerhafte Werte ein Gemeinschafts-Postfach oder eine lokale Sicherung.',
};

vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: (
            key: string,
            defaultOrOptions?: string | Record<string, unknown>,
            options?: Record<string, unknown>,
        ) => {
            const opts = (typeof defaultOrOptions === 'object' ? defaultOrOptions : options) || {};
            let text =
                typeof defaultOrOptions === 'string'
                    ? defaultOrOptions
                    : translations[key] || key;
            for (const [k, v] of Object.entries(opts)) {
                text = text.replace(new RegExp(`{{${k}}}`, 'g'), String(v));
            }
            return text;
        },
    }),
}));

const FULL_PROFILE = {
    id: 'did:key:user1',
    firstName: 'Alice',
    geo: ['48.13:11.58:20'],
};

describe('FirstStepsChecklist (2-phase guided onboarding)', () => {
    beforeEach(() => {
        vi.clearAllMocks();
        localStorage.clear();
    });

    it('shows Phase 1 step 1 (sync) first, supports offline skip, and advances to profileCard', () => {
        const onConnectStarterSync = vi.fn();
        render(
            <FirstStepsChecklist
                hasBackup={false}
                hasContact={false}
                hasVoucher={false}
                hasSync={false}
                userId="did:key:user1"
                profileScope="profile_alice"
                onConnectStarterSync={onConnectStarterSync}
            />,
        );

        const card = screen.getByTestId('first-steps-checklist');
        expect(card).toHaveAttribute('data-phase', 'start');
        expect(screen.getByText('0 von 3 erledigt')).toBeInTheDocument();
        expect(screen.getByTestId('checklist-step-sync')).toBeInTheDocument();
        expect(screen.queryByTestId('checklist-step-profileCard')).not.toBeInTheDocument();

        fireEvent.click(screen.getByTestId('checklist-step-sync'));
        expect(onConnectStarterSync).toHaveBeenCalledTimes(1);

        // Offline bypass opens warning dialog first; Escape closes without skipping
        fireEvent.click(screen.getByTestId('checklist-skip-sync-offline-btn'));
        expect(screen.getByTestId('skip-sync-confirm-setup-btn')).toBeInTheDocument();
        expect(screen.getByTestId('skip-sync-confirm-continue-btn')).toBeInTheDocument();
        fireEvent.keyDown(window, { key: 'Escape' });
        expect(screen.queryByTestId('skip-sync-confirm-setup-btn')).not.toBeInTheDocument();
        expect(screen.getByTestId('checklist-step-sync')).toBeInTheDocument();
        expect(screen.getByText('0 von 3 erledigt')).toBeInTheDocument();

        // Primary action inside warning dialog triggers the existing setup handler
        fireEvent.click(screen.getByTestId('checklist-skip-sync-offline-btn'));
        fireEvent.click(screen.getByTestId('skip-sync-confirm-setup-btn'));
        expect(onConnectStarterSync).toHaveBeenCalledTimes(2);
        expect(screen.getByTestId('checklist-step-sync')).toBeInTheDocument();

        // Explicit secondary confirmation skips to step 2 (profileCard)
        fireEvent.click(screen.getByTestId('checklist-skip-sync-offline-btn'));
        fireEvent.click(screen.getByTestId('skip-sync-confirm-continue-btn'));
        expect(screen.getByText('1 von 3 erledigt')).toBeInTheDocument();
        expect(screen.getByTestId('checklist-step-profileCard')).toBeInTheDocument();
        expect(screen.queryByTestId('checklist-step-sync')).not.toBeInTheDocument();
    });

    it('prioritizes postbox setup over offline skip in tab order and initial dialog focus', () => {
        render(
            <FirstStepsChecklist
                hasBackup={false}
                hasContact={false}
                hasVoucher={false}
                hasSync={false}
                userId="did:key:user1"
                profileScope="profile_alice"
            />,
        );

        const syncBtn = screen.getByTestId('checklist-step-sync');
        const skipLink = screen.getByTestId('checklist-skip-sync-offline-btn');
        // No invalid nested button wrapper around the primary sync CTA
        expect(syncBtn.parentElement?.closest('button')).toBeNull();
        // Primary connect button precedes offline skip link in DOM/tab order
        expect(
            syncBtn.compareDocumentPosition(skipLink) & Node.DOCUMENT_POSITION_FOLLOWING,
        ).toBe(Node.DOCUMENT_POSITION_FOLLOWING);

        fireEvent.click(skipLink);
        const confirmSetupBtn = screen.getByTestId('skip-sync-confirm-setup-btn');
        const confirmSkipLink = screen.getByTestId('skip-sync-confirm-continue-btn');
        // Dialog focuses the recommended postbox setup button immediately on open
        expect(confirmSetupBtn).toHaveFocus();
        // Setup button precedes offline confirmation link in DOM/tab order
        expect(
            confirmSetupBtn.compareDocumentPosition(confirmSkipLink) &
                Node.DOCUMENT_POSITION_FOLLOWING,
        ).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    });

    it('opens profile editor on step 2 and QuickContactModal on step 3 when 0 contacts exist', () => {
        const profileEditorListener = vi.fn();
        const quickContactListener = vi.fn();
        window.addEventListener(OPEN_PROFILE_EDITOR_EVENT, profileEditorListener);
        window.addEventListener(OPEN_QUICK_CONTACT_EVENT, quickContactListener);
        try {
            const { rerender } = render(
                <FirstStepsChecklist
                    hasBackup={false}
                    hasContact={false}
                    hasVoucher={false}
                    hasSync={true}
                    userId="did:key:user1"
                />,
            );

            fireEvent.click(screen.getByTestId('checklist-step-profileCard'));
            expect(profileEditorListener).toHaveBeenCalledTimes(1);

            rerender(
                <FirstStepsChecklist
                    hasBackup={false}
                    hasContact={false}
                    hasVoucher={false}
                    hasSync={true}
                    profile={FULL_PROFILE}
                    userId="did:key:user1"
                />,
            );

            expect(screen.getByTestId('checklist-step-contact')).toBeInTheDocument();
            fireEvent.click(screen.getByTestId('checklist-step-contact'));
            expect(quickContactListener).toHaveBeenCalledTimes(1);
        } finally {
            window.removeEventListener(OPEN_PROFILE_EDITOR_EVENT, profileEditorListener);
            window.removeEventListener(OPEN_QUICK_CONTACT_EVENT, quickContactListener);
        }
    });

    it('routes unrated contact step to address_book with rating hint', () => {
        render(
            <FirstStepsChecklist
                hasBackup={false}
                hasContact={true}
                hasRatedContact={false}
                contactsCount={1}
                hasVoucher={false}
                hasSync={true}
                profile={FULL_PROFILE}
                userId="did:key:user1"
            />,
        );

        const contactStep = screen.getByTestId('checklist-step-contact');
        expect(contactStep).toBeInTheDocument();
        expect(screen.getByText('dashboard.setupChecklist.contactNeedsRatingHint')).toBeInTheDocument();
        fireEvent.click(contactStep);
        expect(mockNavigate).toHaveBeenCalledWith({ view: 'address_book' });
    });

    it('keeps Phase 2 hidden while hasVoucher is false and shows it when hasVoucher is true even if Phase 1 was dismissed', () => {
        const { rerender } = render(
            <FirstStepsChecklist
                hasBackup={false}
                hasIdentityRecovery={false}
                hasContact={false}
                hasVoucher={false}
                hasSync={false}
                userId="did:key:user1"
            />,
        );

        // Dismiss Phase 1 requires confirmation: cancelling keeps it visible
        fireEvent.click(screen.getByTestId('dismiss-checklist-button'));
        expect(screen.getByText(/Schnellstart dauerhaft ausblenden/i)).toBeInTheDocument();
        expect(screen.getByTestId('first-steps-checklist')).toBeInTheDocument();
        fireEvent.click(screen.getByRole('button', { name: /Abbrechen|Cancel/i }));
        expect(screen.getByTestId('first-steps-checklist')).toBeInTheDocument();

        // Confirming dismisses Phase 1
        fireEvent.click(screen.getByTestId('dismiss-checklist-button'));
        fireEvent.click(screen.getByRole('button', { name: /Dauerhaft ausblenden|Hide permanently/i }));
        expect(screen.queryByTestId('first-steps-checklist')).not.toBeInTheDocument();

        // First voucher arrives -> Phase 2 MUST appear independently
        rerender(
            <FirstStepsChecklist
                hasBackup={false}
                hasIdentityRecovery={false}
                hasContact={false}
                hasVoucher={true}
                hasSync={false}
                isStarterSyncOnly={true}
                starterBackupTtlDays={90}
                userId="did:key:user1"
            />,
        );

        const card = screen.getByTestId('first-steps-checklist');
        expect(card).toHaveAttribute('data-phase', 'security');
        expect(screen.getByTestId('checklist-step-recovery')).toBeInTheDocument();
        expect(screen.getByTestId('checklist-step-backup')).toBeInTheDocument();
        expect(screen.getByText(/90 Tagen/)).toBeInTheDocument();

        fireEvent.click(screen.getByTestId('checklist-step-recovery'));
        expect(mockNavigate).toHaveBeenCalledWith({ view: 'settings', initialSection: 'security' });

        fireEvent.click(screen.getByTestId('checklist-step-backup'));
        expect(mockNavigate).toHaveBeenCalledWith({ view: 'settings', initialSection: 'backup' });

        // Dismissing Phase 2 also requires confirmation
        fireEvent.click(screen.getByTestId('dismiss-checklist-button'));
        expect(screen.getByText(/Sicherheits-Hinweise dauerhaft ausblenden/i)).toBeInTheDocument();
        fireEvent.click(screen.getByRole('button', { name: /Abbrechen|Cancel/i }));
        expect(screen.getByTestId('first-steps-checklist')).toBeInTheDocument();
        fireEvent.click(screen.getByTestId('dismiss-checklist-button'));
        fireEvent.click(screen.getByRole('button', { name: /Dauerhaft ausblenden|Hide permanently/i }));
        expect(screen.queryByTestId('first-steps-checklist')).not.toBeInTheDocument();
    });

    it('hides completely for configured users even when optional quickPin is not set', () => {
        render(
            <FirstStepsChecklist
                hasBackup={true}
                hasIdentityRecovery={true}
                hasQuickPin={false}
                hasContact={true}
                hasRatedContact={true}
                contactsCount={1}
                hasVoucher={true}
                hasSync={true}
                profile={FULL_PROFILE}
                userId="did:key:user1"
            />,
        );

        expect(screen.queryByTestId('first-steps-checklist')).not.toBeInTheDocument();
    });

    it('opens full setup checklist modal via button and suppresses render while loading', () => {
        const openListener = vi.fn();
        window.addEventListener(OPEN_SETUP_CHECKLIST_EVENT, openListener);
        try {
            const { rerender } = render(
                <FirstStepsChecklist
                    isLoading={true}
                    hasBackup={false}
                    hasContact={false}
                    hasVoucher={false}
                    hasSync={false}
                    userId="did:key:user1"
                />,
            );
            expect(screen.queryByTestId('first-steps-checklist')).not.toBeInTheDocument();

            rerender(
                <FirstStepsChecklist
                    isLoading={false}
                    hasBackup={false}
                    hasContact={false}
                    hasVoucher={false}
                    hasSync={false}
                    userId="did:key:user1"
                />,
            );
            fireEvent.click(screen.getByTestId('open-full-checklist-button'));
            expect(openListener).toHaveBeenCalledTimes(1);
        } finally {
            window.removeEventListener(OPEN_SETUP_CHECKLIST_EVENT, openListener);
        }
    });

    it('isolates dismissal state per scope and clears both phase keys via clearFirstStepsDismissed', () => {
        const { unmount } = render(
            <FirstStepsChecklist
                hasBackup={false}
                hasContact={false}
                hasVoucher={false}
                hasSync={false}
                userId="did:key:alice"
            />,
        );
        fireEvent.click(screen.getByTestId('dismiss-checklist-button'));
        fireEvent.click(screen.getByRole('button', { name: /Dauerhaft ausblenden|Hide permanently/i }));
        expect(screen.queryByTestId('first-steps-checklist')).not.toBeInTheDocument();
        unmount();

        // Bob is unaffected
        const bob = render(
            <FirstStepsChecklist
                hasBackup={false}
                hasContact={false}
                hasVoucher={false}
                hasSync={false}
                userId="did:key:bob"
            />,
        );
        expect(screen.getByTestId('first-steps-checklist')).toBeInTheDocument();
        bob.unmount();

        // Clearing Alice restores Phase 1
        clearFirstStepsDismissed('did:key:alice');
        render(
            <FirstStepsChecklist
                hasBackup={false}
                hasContact={false}
                hasVoucher={false}
                hasSync={false}
                userId="did:key:alice"
            />,
        );
        expect(screen.getByTestId('first-steps-checklist')).toBeInTheDocument();
    });
});
