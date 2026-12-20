import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { StarterSyncConfirmModal } from '../StarterSyncConfirmModal';

const {
    probeSyncConnectCandidateMock,
    startBackgroundPowConnectMock,
    getSyncConnectStatusMock,
    savePublicSyncMock,
    openUrlMock,
    protectActionMock,
} = vi.hoisted(() => ({
    probeSyncConnectCandidateMock: vi.fn(),
    startBackgroundPowConnectMock: vi.fn(),
    getSyncConnectStatusMock: vi.fn(),
    savePublicSyncMock: vi.fn(),
    openUrlMock: vi.fn(),
    protectActionMock: vi.fn(),
}));

vi.mock('react-i18next', () => ({
    useTranslation: () => ({
        t: (key: string, opts?: string | { defaultValue?: string; count?: number; host?: string }) => {
            let txt = typeof opts === 'string' ? opts : opts?.defaultValue ?? key;
            if (typeof opts === 'object' && opts !== null) {
                if (opts.count !== undefined) {
                    txt = txt.includes('{{count}}')
                        ? txt.replace('{{count}}', String(opts.count))
                        : `${txt}:${opts.count}`;
                }
                if (opts.host !== undefined) txt = txt.replace('{{host}}', opts.host);
            }
            return txt;
        },
    }),
}));

vi.mock('@tauri-apps/plugin-opener', () => ({
    openUrl: openUrlMock,
}));

vi.mock('../../../../context/SessionContext', () => ({
    useOptionalSession: () => ({
        protectAction: protectActionMock,
    }),
}));

vi.mock('../../../../services/marketService', () => ({
    marketService: {
        probeSyncConnectCandidate: probeSyncConnectCandidateMock,
        startBackgroundPowConnect: startBackgroundPowConnectMock,
        getSyncConnectStatus: getSyncConnectStatusMock,
        savePublicSync: savePublicSyncMock,
    },
}));

describe('StarterSyncConfirmModal', () => {
    const dualGateCandidate = {
        writeUrl: 'https://starter.example.org/sync.php',
        readUrl: 'https://starter.example.org/d',
        dropPub: 'aa'.repeat(32),
        registerUrl: 'https://starter.example.org/register',
        accessPubkey: 'bb'.repeat(32),
        authorizedChannels: [],
        registrationGates: ['email', 'pow'],
        powDifficultyBits: 26,
        isStarterSync: true,
    };

    beforeEach(() => {
        probeSyncConnectCandidateMock.mockReset();
        startBackgroundPowConnectMock.mockReset();
        getSyncConnectStatusMock.mockReset();
        savePublicSyncMock.mockReset();
        openUrlMock.mockReset();
        protectActionMock.mockReset();

        getSyncConnectStatusMock.mockResolvedValue({
            jobId: 0,
            phase: 'idle',
            attempt: 0,
            total: 0,
            highLoadFallback: false,
            isStarterSync: false,
        });
        protectActionMock.mockImplementation(async (cb: (pwd: string | null) => Promise<unknown>) => cb('secret'));
        openUrlMock.mockResolvedValue(undefined);
        probeSyncConnectCandidateMock.mockResolvedValue({
            primary: dualGateCandidate,
            fallbackUrls: ['https://fallback.example.org/sync.php'],
        });
        savePublicSyncMock.mockResolvedValue({
            ...dualGateCandidate,
            accessPubkey: 'cc'.repeat(32),
            registrationMode: 'email',
        });
        startBackgroundPowConnectMock.mockResolvedValue({
            jobId: 1,
            phase: 'solving_pow',
            serverHost: 'starter.example.org',
            difficultyBits: 26,
            attempt: 1,
            total: 1,
            highLoadFallback: true,
            isStarterSync: true,
        });
    });

    it('probes candidate in step 1, shows email and high-load background PoW choices in step 2, and launches PoW in background', async () => {
        const onClose = vi.fn();

        render(
            <StarterSyncConfirmModal
                isOpen={true}
                onClose={onClose}
                excludeUrls={['https://skip.example.org/sync.php']}
            />,
        );

        expect(probeSyncConnectCandidateMock).not.toHaveBeenCalled();
        expect(screen.getByTestId('starter-sync-confirm-content')).toBeInTheDocument();

        fireEvent.click(screen.getByTestId('starter-sync-confirm-btn'));

        await waitFor(() => {
            expect(probeSyncConnectCandidateMock).toHaveBeenCalledWith(null, ['https://skip.example.org/sync.php']);
            expect(screen.getByTestId('sync-connect-choose-step')).toBeInTheDocument();
        });

        expect(screen.getByTestId('sync-connect-method-email')).toBeInTheDocument();
        const powBtn = screen.getByTestId('sync-connect-method-pow');
        expect(powBtn).toBeInTheDocument();
        expect(powBtn).toHaveTextContent('settings.starterSyncModal.methodPowHighLoadHint');
        expect(screen.queryByTestId('sync-connect-method-web')).not.toBeInTheDocument();

        fireEvent.click(powBtn);

        await waitFor(() => {
            expect(protectActionMock).toHaveBeenCalledWith(expect.any(Function), {
                requireFullAccess: true,
            });
            expect(startBackgroundPowConnectMock).toHaveBeenCalledWith(
                ['https://starter.example.org/sync.php', 'https://fallback.example.org/sync.php'],
                true,
                'secret',
            );
            expect(onClose).toHaveBeenCalledTimes(1);
        });
    });

    it('saves pending_auth with registrationMode=email and opens registerUrl with the SAVED accessPubkey', async () => {
        const onConnected = vi.fn();
        const onClose = vi.fn();

        render(
            <StarterSyncConfirmModal
                isOpen={true}
                onClose={onClose}
                onConnected={onConnected}
                singleTarget={{
                    ...dualGateCandidate,
                    writeUrl: 'https://community.example.org/sync.php',
                    registerUrl: 'https://community.example.org/register?lang=de',
                    isStarterSync: false,
                    registrationGates: ['email'],
                }}
            />,
        );

        // singleTarget jumps directly to step 2 (choose)
        expect(screen.getByTestId('sync-connect-choose-step')).toBeInTheDocument();
        expect(screen.queryByTestId('sync-connect-method-pow')).not.toBeInTheDocument();

        fireEvent.click(screen.getByTestId('sync-connect-method-email'));

        await waitFor(() => {
            expect(savePublicSyncMock).toHaveBeenCalledWith(
                expect.objectContaining({
                    writeUrl: 'https://community.example.org/sync.php',
                    enabled: false,
                    isStarterSync: false,
                    registrationMode: 'email',
                }),
                'secret',
            );
            // Must use saved.accessPubkey ('cc'.repeat(32)), NOT candidate.accessPubkey ('bb'.repeat(32))
            expect(openUrlMock).toHaveBeenCalledWith(
                `https://community.example.org/register?lang=de&key=${'cc'.repeat(32)}`,
            );
            expect(onConnected).toHaveBeenCalledTimes(1);
            expect(onClose).toHaveBeenCalledTimes(1);
        });
    });

    it('supports listMode probing and passes listUrl with isStarterTarget=false', async () => {
        render(
            <StarterSyncConfirmModal
                isOpen={true}
                onClose={vi.fn()}
                listMode={{
                    listUrl: 'https://verein.example/sync-list.json',
                    title: 'Vereins-Liste',
                    serverCount: 3,
                    verifiedManifest: false,
                }}
            />,
        );

        expect(screen.getByTestId('sync-list-confirm-content')).toHaveTextContent('Vereins-Liste');
        expect(screen.getByTestId('sync-list-confirm-content')).toHaveTextContent('serverCount:3');
        expect(screen.getByTestId('sync-list-confirm-content')).toHaveTextContent(/communityBadge|Gemeinschaft/i);
        fireEvent.click(screen.getByTestId('starter-sync-confirm-btn'));

        await waitFor(() => {
            expect(probeSyncConnectCandidateMock).toHaveBeenCalledWith('https://verein.example/sync-list.json', undefined);
            expect(screen.getByTestId('sync-connect-choose-step')).toBeInTheDocument();
        });

        fireEvent.click(screen.getByTestId('sync-connect-method-pow'));
        await waitFor(() => {
            expect(startBackgroundPowConnectMock).toHaveBeenCalledWith(
                ['https://starter.example.org/sync.php', 'https://fallback.example.org/sync.php'],
                false,
                'secret',
            );
        });
    });

    it('does not show elevated spam-protection hint at 25 bits', async () => {
        probeSyncConnectCandidateMock.mockResolvedValueOnce({
            primary: { ...dualGateCandidate, powDifficultyBits: 25 },
            fallbackUrls: [],
        });

        render(<StarterSyncConfirmModal isOpen={true} onClose={vi.fn()} />);
        fireEvent.click(screen.getByTestId('starter-sync-confirm-btn'));

        await waitFor(() => {
            expect(screen.getByTestId('sync-connect-method-pow')).toBeInTheDocument();
        });
        expect(screen.getByTestId('sync-connect-method-pow')).not.toHaveTextContent(
            'settings.starterSyncModal.methodPowHighLoadHint',
        );
    });

    it('renders generic browser registration fallback for code/open gates and warns if background setup is already active', async () => {
        getSyncConnectStatusMock.mockResolvedValue({
            jobId: 9,
            phase: 'solving_pow',
            serverHost: 'busy.example.org',
            attempt: 1,
            total: 1,
            highLoadFallback: false,
            isStarterSync: true,
        });

        render(
            <StarterSyncConfirmModal
                isOpen={true}
                onClose={vi.fn()}
                singleTarget={{
                    ...dualGateCandidate,
                    registrationGates: ['code'],
                    registerUrl: 'https://invite.example.org/join',
                }}
            />,
        );

        expect(await screen.findByTestId('sync-connect-already-running-hint')).toBeInTheDocument();
        expect(screen.getByTestId('sync-connect-method-web')).toBeInTheDocument();
        expect(screen.queryByTestId('sync-connect-method-email')).not.toBeInTheDocument();
        expect(screen.queryByTestId('sync-connect-method-pow')).not.toBeInTheDocument();
    });

    it('shows error box when probing candidate fails', async () => {
        probeSyncConnectCandidateMock.mockRejectedValueOnce(new Error('network unreachable'));

        render(
            <StarterSyncConfirmModal
                isOpen={true}
                onClose={vi.fn()}
            />,
        );

        fireEvent.click(screen.getByTestId('starter-sync-confirm-btn'));

        await waitFor(() => {
            expect(screen.getByTestId('starter-sync-error-box')).toBeInTheDocument();
            expect(screen.getByTestId('starter-sync-error-box')).toHaveTextContent('network unreachable');
        });
        expect(screen.queryByTestId('sync-connect-choose-step')).not.toBeInTheDocument();
    });

    it('saves directly and closes when probed candidate is already authorized', async () => {
        const onConnected = vi.fn();
        const onClose = vi.fn();
        probeSyncConnectCandidateMock.mockResolvedValueOnce({
            primary: {
                ...dualGateCandidate,
                authorizedChannels: ['post', 'card'],
            },
            fallbackUrls: [],
        });
        savePublicSyncMock.mockResolvedValueOnce({
            ...dualGateCandidate,
            authorizedChannels: ['post', 'card'],
        });

        render(
            <StarterSyncConfirmModal
                isOpen={true}
                onClose={onClose}
                onConnected={onConnected}
            />,
        );

        fireEvent.click(screen.getByTestId('starter-sync-confirm-btn'));

        await waitFor(() => {
            expect(savePublicSyncMock).toHaveBeenCalledWith(
                expect.objectContaining({
                    writeUrl: 'https://starter.example.org/sync.php',
                    enabled: true,
                    isStarterSync: true,
                }),
                'secret',
            );
            expect(onConnected).toHaveBeenCalledTimes(1);
            expect(onClose).toHaveBeenCalledTimes(1);
        });
        expect(screen.queryByTestId('sync-connect-choose-step')).not.toBeInTheDocument();
        expect(openUrlMock).not.toHaveBeenCalled();
        expect(startBackgroundPowConnectMock).not.toHaveBeenCalled();
    });

    it('re-enables with enabled=true when browser method discovers already-authorized channels', async () => {
        const onConnected = vi.fn();
        const onClose = vi.fn();
        savePublicSyncMock
            .mockResolvedValueOnce({
                ...dualGateCandidate,
                authorizedChannels: ['post', 'card'],
            })
            .mockResolvedValueOnce({
                ...dualGateCandidate,
                authorizedChannels: ['post', 'card'],
            });

        render(
            <StarterSyncConfirmModal
                isOpen={true}
                onClose={onClose}
                onConnected={onConnected}
                singleTarget={dualGateCandidate}
            />,
        );

        fireEvent.click(screen.getByTestId('sync-connect-method-email'));

        await waitFor(() => {
            expect(savePublicSyncMock).toHaveBeenCalledTimes(2);
            expect(savePublicSyncMock).toHaveBeenNthCalledWith(
                2,
                expect.objectContaining({ enabled: true }),
                'secret',
            );
            expect(openUrlMock).not.toHaveBeenCalled();
            expect(onConnected).toHaveBeenCalledTimes(1);
            expect(onClose).toHaveBeenCalledTimes(1);
        });
    });

    it('preserves hash fragments and replaces duplicate key query param when building email registerUrl', async () => {
        render(
            <StarterSyncConfirmModal
                isOpen={true}
                onClose={vi.fn()}
                singleTarget={{
                    ...dualGateCandidate,
                    registerUrl: 'https://community.example.org/register?key=old&lang=de#email',
                    registrationGates: ['email'],
                }}
            />,
        );

        fireEvent.click(screen.getByTestId('sync-connect-method-email'));

        await waitFor(() => {
            expect(openUrlMock).toHaveBeenCalledWith(
                `https://community.example.org/register?key=${'cc'.repeat(32)}&lang=de#email`,
            );
        });
    });
});
