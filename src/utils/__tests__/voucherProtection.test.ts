import { describe, it, expect } from 'vitest';
import {
    NOTARY_CELL_ISSUANCE_ENABLED,
    classifySelectedOfflineStatus,
    resolveCreationProtectionPreview,
    resolveVoucherProtectionKind,
} from '../voucherProtection';
import type { LockProtectionOverviewDto, VoucherSummary } from '../../types';

function makeVoucher(
    id: string,
    overrides: Partial<VoucherSummary> = {},
): VoucherSummary {
    return {
        localInstanceId: id,
        status: 'active',
        validUntil: '2028-01-01T00:00:00Z',
        creatorId: 'did:key:zAlice',
        description: '',
        currentAmount: '10',
        unit: 'Taler',
        rawStandardName: 'FreeTaler',
        voucherStandardUuid: 'std-1',
        transactionCount: 0,
        signaturesCount: 0,
        hasCollateral: false,
        isTestVoucher: false,
        displayCurrency: 'Taler',
        displayStandardName: 'FreeTaler',
        allowPartialTransfers: true,
        ...overrides,
    };
}

describe('voucherProtection helpers', () => {
    it('keeps notary cell issuance flag disabled until Phase 2 issuance lands', () => {
        expect(NOTARY_CELL_ISSUANCE_ENABLED).toBe(false);
    });

    it('resolves protection kind for test, online postbox, notary cell, offline, expired, and unknown vouchers', () => {
        expect(
            resolveVoucherProtectionKind({
                isTestVoucher: true,
                hasLayer2Anchor: false,
                l2BackendKind: 'none',
            }),
        ).toBe('offline_only');

        expect(
            resolveVoucherProtectionKind({
                isTestVoucher: true,
                hasLayer2Anchor: true,
                l2BackendKind: 'sync_lock',
                pastL2Retention: false,
            }),
        ).toBe('online_postbox');

        expect(
            resolveVoucherProtectionKind({
                isTestVoucher: false,
                hasLayer2Anchor: true,
                l2BackendKind: 'sync_lock',
                pastL2Retention: false,
            }),
        ).toBe('online_postbox');

        expect(
            resolveVoucherProtectionKind({
                isTestVoucher: false,
                hasLayer2Anchor: true,
                l2BackendKind: 'hmnn',
                pastL2Retention: false,
            }),
        ).toBe('notary_cell');

        expect(
            resolveVoucherProtectionKind({
                isTestVoucher: false,
                hasLayer2Anchor: false,
                l2BackendKind: 'none',
                pastL2Retention: true,
            }),
        ).toBe('offline_only');

        expect(
            resolveVoucherProtectionKind({
                isTestVoucher: false,
                hasLayer2Anchor: true,
                l2BackendKind: 'sync_lock',
                pastL2Retention: true,
            }),
        ).toBe('protection_expired');

        expect(
            resolveVoucherProtectionKind({
                isTestVoucher: false,
                hasLayer2Anchor: true,
                l2BackendKind: 'hmnn',
                pastL2Retention: true,
            }),
        ).toBe('protection_expired');

        expect(
            resolveVoucherProtectionKind({
                isTestVoucher: false,
                hasLayer2Anchor: true,
            }),
        ).toBe('online_postbox');

        expect(
            resolveVoucherProtectionKind({
                isTestVoucher: false,
                hasLayer2Anchor: false,
            }),
        ).toBe('offline_only');

        expect(resolveVoucherProtectionKind({ isTestVoucher: false })).toBeNull();
    });

    it('resolves creation protection preview for no-service, manual offline, live host, and offline-cached cases', () => {
        expect(
            resolveCreationProtectionPreview({
                allowOfflineOnly: false,
                lockOverview: {
                    status: 'none',
                    readyTrustedCount: 0,
                    servers: [],
                    hasOfflineCachedAnchor: false,
                    expectedSource: 'none',
                    unresolvedIntentsCount: 0,
                    pendingRestoreReconciliation: false,
                },
            }),
        ).toEqual({ kind: 'offline_only', reason: 'no_service' });

        const liveOverview: LockProtectionOverviewDto = {
            status: 'ready',
            readyTrustedCount: 1,
            expectedLockPub: 'pub-a',
            expectedSource: 'live',
            servers: [
                {
                    lockPub: 'pub-a',
                    adminPub: 'aa'.repeat(32),
                    writeUrl: 'https://postbox.example/api/sync.php',
                    readUrl: 'https://postbox.example/d',
                    source: 'public',
                    trusted: true,
                    status: 'ok',
                    allowPowTickets: true,
                    maxRetentionQuarter: 8200,
                    probedAtSecs: 1_760_000_000,
                },
            ],
            hasOfflineCachedAnchor: false,
            unresolvedIntentsCount: 0,
            pendingRestoreReconciliation: false,
        };

        expect(
            resolveCreationProtectionPreview({
                allowOfflineOnly: true,
                lockOverview: liveOverview,
            }),
        ).toEqual({ kind: 'offline_only', reason: 'manual_choice' });

        expect(
            resolveCreationProtectionPreview({
                allowOfflineOnly: false,
                lockOverview: liveOverview,
            }),
        ).toEqual({ kind: 'online_postbox', mode: 'live', host: 'postbox.example' });

        const cachedOverview: LockProtectionOverviewDto = {
            status: 'ready',
            readyTrustedCount: 0,
            servers: [],
            hasOfflineCachedAnchor: true,
            expectedSource: 'cached',
            unresolvedIntentsCount: 0,
            pendingRestoreReconciliation: false,
        };

        expect(
            resolveCreationProtectionPreview({
                allowOfflineOnly: false,
                lockOverview: cachedOverview,
            }),
        ).toEqual({ kind: 'online_postbox', mode: 'cached', host: null });

        const cachedOfflineServerOverview: LockProtectionOverviewDto = {
            status: 'degraded',
            readyTrustedCount: 0,
            servers: [
                {
                    writeUrl: 'https://offline-postbox.example/sync.php',
                    readUrl: 'https://offline-postbox.example/d',
                    adminPub: 'aa'.repeat(32),
                    lockPub: 'bb'.repeat(32),
                    source: 'public',
                    status: 'cached_offline',
                    trusted: true,
                    allowPowTickets: false,
                    maxRetentionQuarter: 8250,
                    probedAtSecs: 1_760_000_000,
                },
            ],
            hasOfflineCachedAnchor: true,
            expectedLockPub: 'bb'.repeat(32),
            expectedSource: 'cached',
            unresolvedIntentsCount: 0,
            pendingRestoreReconciliation: false,
        };

        expect(
            resolveCreationProtectionPreview({
                allowOfflineOnly: false,
                lockOverview: cachedOfflineServerOverview,
                selectedLockPub: 'bb'.repeat(32),
            }),
        ).toEqual({
            kind: 'online_postbox',
            mode: 'cached',
            host: 'offline-postbox.example',
        });
    });

    it('classifies selected vouchers (including test vouchers) as none, all_offline, or mixed_with_offline', () => {
        const online = makeVoucher('v-online', { hasLayer2Anchor: true, l2BackendKind: 'sync_lock' });
        const offline = makeVoucher('v-offline', { hasLayer2Anchor: false, l2BackendKind: 'none' });
        const testOffline = makeVoucher('v-test-off', { isTestVoucher: true, hasLayer2Anchor: false, l2BackendKind: 'none' });
        const testOnline = makeVoucher('v-test-on', { isTestVoucher: true, hasLayer2Anchor: true, l2BackendKind: 'sync_lock' });
        const all = [online, offline, testOffline, testOnline];

        expect(classifySelectedOfflineStatus(new Map(), all)).toBe('none');
        expect(classifySelectedOfflineStatus(new Map([['v-test-off', '10']]), all)).toBe('all_offline');
        expect(classifySelectedOfflineStatus(new Map([['v-test-on', '10']]), all)).toBe('none');
        expect(classifySelectedOfflineStatus(new Map([['v-online', '10']]), all)).toBe('none');
        expect(classifySelectedOfflineStatus(new Map([['v-offline', '10']]), all)).toBe('all_offline');
        expect(
            classifySelectedOfflineStatus(
                new Map([
                    ['v-online', '10'],
                    ['v-test-off', '10'],
                ]),
                all,
            ),
        ).toBe('mixed_with_offline');
    });

    it('isSelectableLockServer rejects untrusted, failing, or missing-lockPub servers', async () => {
        const { isSelectableLockServer } = await import('../voucherProtection');
        const base = {
            writeUrl: 'https://lock.example/sync.php',
            readUrl: 'https://lock.example/d',
            adminPub: 'aa'.repeat(32),
            lockPub: 'bb'.repeat(32),
            source: 'public' as const,
            status: 'ok' as const,
            trusted: true,
            allowPowTickets: false,
            maxRetentionQuarter: 8250,
            probedAtSecs: 1_760_000_000,
        };
        expect(isSelectableLockServer(base)).toBe(true);
        expect(isSelectableLockServer({ ...base, status: 'cached_offline' })).toBe(true);
        expect(isSelectableLockServer({ ...base, trusted: false })).toBe(false);
        expect(isSelectableLockServer({ ...base, status: 'unreachable' })).toBe(false);
        expect(isSelectableLockServer({ ...base, lockPub: '   ' })).toBe(false);
    });
});
