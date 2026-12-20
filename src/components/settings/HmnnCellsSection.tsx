import React, { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { openUrl } from '@tauri-apps/plugin-opener';
import { ExternalLink, QrCode, RefreshCw, ShieldAlert, Trash2, Users } from 'lucide-react';
import { hmnnService, HmnnCellSummaryDto } from '../../services/hmnnService';
import { protectCommandOptions } from '../../services/commandPolicy';
import type { ProtectActionOptions } from '../../context/SessionContext';
import { Button } from '../ui/Button';
import { ConfirmationModal } from '../ui/ConfirmationModal';
import { QrScannerModal } from '../ui/QrScannerModal';
import { translateError } from '../../utils/errorHelper';
import { buildCellUri, parseCellUri } from '../../utils/humocoUri';
import { notifySyncStatusUpdated } from '../../utils/syncEvents';
import {
    HMNN_CELL_DRAFT_KEY,
    HUMOCO_SYNC_DRAFT_UPDATED_EVENT,
    getSessionDraft,
    isSafeExternalSyncUrl,
    setSessionDraft,
} from './sync/syncHelpers';

export interface HmnnCellsSectionProps {
    protectAction: <T>(
        fn: (password: string | null) => Promise<T>,
        options?: ProtectActionOptions,
    ) => Promise<T | void>;
}

export const HmnnCellsSection: React.FC<HmnnCellsSectionProps> = ({ protectAction }) => {
    const { t } = useTranslation();
    const [cells, setCells] = useState<HmnnCellSummaryDto[]>([]);
    const [joinUri, setJoinUri] = useState('');
    const [busyNetHex, setBusyNetHex] = useState<string | null>(null);
    const [isJoining, setIsJoining] = useState(false);
    const [errorMsg, setErrorMsg] = useState<string | null>(null);
    const [isQrScannerOpen, setIsQrScannerOpen] = useState(false);
    const [pendingRemoveCell, setPendingRemoveCell] = useState<HmnnCellSummaryDto | null>(null);
    const mountedRef = useRef(true);

    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
        };
    }, []);

    useEffect(() => {
        const applyDraft = () => {
            const draft = getSessionDraft(HMNN_CELL_DRAFT_KEY);
            if (draft) {
                setJoinUri(draft);
                setSessionDraft(HMNN_CELL_DRAFT_KEY, '');
            }
        };
        applyDraft();
        if (typeof window === 'undefined') return;
        const onDraftUpdated = (ev: Event) => {
            const detail = (ev as CustomEvent<{ key?: string; value?: string }>).detail;
            if (detail?.key === HMNN_CELL_DRAFT_KEY && detail.value) {
                applyDraft();
            }
        };
        window.addEventListener(HUMOCO_SYNC_DRAFT_UPDATED_EVENT, onDraftUpdated);
        return () => window.removeEventListener(HUMOCO_SYNC_DRAFT_UPDATED_EVENT, onDraftUpdated);
    }, []);

    const loadCells = useCallback(async () => {
        if (typeof hmnnService.listHmnnCells !== 'function') return;
        try {
            const list = await hmnnService.listHmnnCells();
            if (mountedRef.current && Array.isArray(list)) {
                setCells(list);
            }
        } catch {
            // Keep quiet if profile is locked or state not yet initialized.
        }
    }, []);

    useEffect(() => {
        void loadCells();
    }, [loadCells]);

    const handleJoin = async (e: React.FormEvent) => {
        e.preventDefault();
        const trimmed = joinUri.trim();
        if (!trimmed || isJoining) return;
        setErrorMsg(null);
        setIsJoining(true);
        try {
            const added = await protectAction(
                async (password) => await hmnnService.joinHmnnCell(trimmed, password),
                protectCommandOptions('join_hmnn_cell'),
            );
            if (added && mountedRef.current) {
                setCells((prev) => [...prev.filter((c) => c.networkIdHex !== added.networkIdHex), added]);
                setJoinUri('');
                notifySyncStatusUpdated();
            }
        } catch (err) {
            if (mountedRef.current) setErrorMsg(translateError(err, t));
        } finally {
            if (mountedRef.current) setIsJoining(false);
        }
    };

    const handleQrScan = (scanned: string) => {
        setIsQrScannerOpen(false);
        const trimmed = scanned.trim();
        const parsed = parseCellUri(trimmed);
        if (!parsed) {
            setErrorMsg(t('settings.hmnnInvalidQrUri'));
            return;
        }
        setErrorMsg(null);
        setJoinUri(buildCellUri(parsed));
    };

    const handleOpenExternalUrl = async (url: string) => {
        const trimmed = url.trim();
        if (!isSafeExternalSyncUrl(trimmed)) {
            setErrorMsg(t('settings.hmnnUnsafeExternalUrl'));
            return;
        }
        try {
            await openUrl(trimmed);
        } catch (err) {
            setErrorMsg(translateError(err, t));
        }
    };

    const handleRefresh = async (networkIdHex: string) => {
        setErrorMsg(null);
        setBusyNetHex(networkIdHex);
        try {
            const updated = await protectAction(
                async (password) => await hmnnService.refreshHmnnCell(networkIdHex, password),
                protectCommandOptions('refresh_hmnn_cell'),
            );
            if (updated && mountedRef.current) {
                setCells((prev) =>
                    prev.map((c) => (c.networkIdHex === updated.networkIdHex ? updated : c)),
                );
            }
        } catch (err) {
            if (mountedRef.current) setErrorMsg(translateError(err, t));
        } finally {
            if (mountedRef.current) setBusyNetHex(null);
        }
    };

    const handleSwitchPrimary = async (networkIdHex: string, serverId: number) => {
        setErrorMsg(null);
        setBusyNetHex(networkIdHex);
        try {
            const updated = await protectAction(
                async (password) =>
                    await hmnnService.switchHmnnPrimaryIssuer(networkIdHex, serverId, password),
                protectCommandOptions('switch_hmnn_primary_issuer'),
            );
            if (updated && mountedRef.current) {
                setCells((prev) =>
                    prev.map((c) => (c.networkIdHex === updated.networkIdHex ? updated : c)),
                );
            }
        } catch (err) {
            if (mountedRef.current) setErrorMsg(translateError(err, t));
        } finally {
            if (mountedRef.current) setBusyNetHex(null);
        }
    };

    const handleConfirmRemove = async () => {
        const target = pendingRemoveCell;
        if (!target) return;
        setPendingRemoveCell(null);
        const networkIdHex = target.networkIdHex;
        setErrorMsg(null);
        setBusyNetHex(networkIdHex);
        try {
            const removed = await protectAction(
                async (password) => {
                    await hmnnService.removeHmnnCell(networkIdHex, password);
                    return true;
                },
                protectCommandOptions('remove_hmnn_cell'),
            );
            if (removed && mountedRef.current) {
                setCells((prev) => prev.filter((c) => c.networkIdHex !== networkIdHex));
                notifySyncStatusUpdated();
            }
        } catch (err) {
            if (mountedRef.current) setErrorMsg(translateError(err, t));
        } finally {
            if (mountedRef.current) setBusyNetHex(null);
        }
    };

    return (
        <div className="pt-4 border-t border-theme-subtle space-y-3" data-testid="hmnn-cells-section">
            <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                    <Users size={15} className="text-theme-primary" />
                    <span className="text-xs font-black uppercase tracking-wider text-theme-secondary">
                        {t('settings.hmnnCellsTitle')}
                    </span>
                </div>
                <span className="text-[11px] font-medium text-theme-light">
                    {cells.length} {t('settings.hmnnCellsCountLabel')}
                </span>
            </div>

            <form onSubmit={handleJoin} className="flex flex-col sm:flex-row gap-2">
                <input
                    type="text"
                    value={joinUri}
                    onChange={(e) => setJoinUri(e.target.value)}
                    placeholder="humoco://cell?net=...&url=https://..."
                    data-testid="hmnn-join-uri-input"
                    className="flex-1 px-3 py-2 text-xs rounded-xl border border-theme-subtle bg-white text-theme-primary focus:outline-none focus:ring-2 focus:ring-theme-primary/20"
                />
                <Button
                    type="button"
                    variant="outline"
                    size="xs"
                    onClick={() => setIsQrScannerOpen(true)}
                    title={t('settings.syncScanQrBtn', 'QR-Code scannen')}
                    aria-label={t('settings.syncScanQrBtn', 'QR-Code scannen')}
                    data-testid="hmnn-scan-qr-btn"
                    className="shrink-0 px-2.5"
                >
                    <QrCode size={15} />
                </Button>
                <Button
                    type="submit"
                    size="xs"
                    disabled={!joinUri.trim() || isJoining}
                    data-testid="hmnn-join-submit-btn"
                >
                    {t('settings.hmnnJoinBtn')}
                </Button>
            </form>

            {errorMsg && (
                <div className="p-2.5 rounded-xl bg-rose-50 border border-rose-200 text-xs text-rose-800 flex items-start gap-2">
                    <ShieldAlert size={14} className="shrink-0 mt-0.5 text-rose-600" />
                    <span>{errorMsg}</span>
                </div>
            )}

            {cells.length === 0 ? (
                <p className="text-xs text-theme-light italic">{t('settings.hmnnNoCellsHint')}</p>
            ) : (
                <div className="space-y-2.5">
                    {cells.map((cell) => (
                        <div
                            key={cell.networkIdHex}
                            className="p-3.5 rounded-2xl border border-theme-subtle bg-white/80 space-y-2.5"
                            data-testid={`hmnn-cell-card-${cell.networkIdHex.slice(0, 8)}`}
                        >
                            <div className="flex items-start justify-between gap-2 flex-wrap">
                                <div>
                                    <div className="flex items-center gap-2 flex-wrap">
                                        <span className="text-xs font-black text-theme-primary">
                                            {cell.cellName}
                                        </span>
                                        <span className="text-[10px] font-bold px-2 py-0.5 rounded-full bg-emerald-100 text-emerald-800">
                                            {t('settings.hmnnAvailableLabel')}: {cell.totalAvailableUnits}
                                        </span>
                                        {cell.activeRoamingPassCount > 0 && (
                                            <span className="text-[10px] font-bold px-2 py-0.5 rounded-full bg-sky-100 text-sky-800">
                                                {t('settings.hmnnBackupReadyLabel')}
                                            </span>
                                        )}
                                    </div>
                                    {cell.escrowedUnits > 0 && (
                                        <p className="text-[11px] text-theme-light mt-0.5">
                                            {t('settings.hmnnReserveHint', { count: cell.escrowedUnits })}
                                        </p>
                                    )}
                                    {cell.lowBalanceWarning && (
                                        <p className="text-[11px] text-amber-700 font-semibold mt-0.5">
                                            {t('settings.hmnnLowBalanceNotice')}
                                        </p>
                                    )}
                                </div>

                                <div className="flex items-center gap-1.5">
                                    <button
                                        type="button"
                                        onClick={() => handleRefresh(cell.networkIdHex)}
                                        disabled={busyNetHex === cell.networkIdHex}
                                        title={t('settings.hmnnRefreshBtn')}
                                        className="p-1.5 rounded-lg border border-theme-subtle text-theme-secondary hover:bg-slate-100 cursor-pointer"
                                    >
                                        <RefreshCw
                                            size={13}
                                            className={busyNetHex === cell.networkIdHex ? 'animate-spin' : ''}
                                        />
                                    </button>
                                    <button
                                        type="button"
                                        onClick={() => setPendingRemoveCell(cell)}
                                        disabled={busyNetHex === cell.networkIdHex}
                                        title={t('settings.hmnnRemoveBtn')}
                                        aria-label={t('settings.hmnnRemoveBtn')}
                                        data-testid={`hmnn-remove-btn-${cell.networkIdHex.slice(0, 8)}`}
                                        className="p-1.5 rounded-lg border border-rose-200 text-rose-700 hover:bg-rose-50 cursor-pointer"
                                    >
                                        <Trash2 size={13} />
                                    </button>
                                </div>
                            </div>

                            <div className="flex items-center justify-between gap-2 flex-wrap pt-1 border-t border-theme-subtle/50">
                                {cell.issuers.length > 1 && (
                                    <label className="flex items-center gap-1.5 text-[11px] text-theme-secondary font-medium">
                                        <span>{t('settings.hmnnSwitchIssuerLabel')}:</span>
                                        <select
                                            value={cell.primaryServerId}
                                            disabled={busyNetHex === cell.networkIdHex}
                                            onChange={(e) =>
                                                handleSwitchPrimary(
                                                    cell.networkIdHex,
                                                    Number.parseInt(e.target.value, 10),
                                                )
                                            }
                                            className="px-2 py-1 rounded-lg border border-theme-subtle bg-white text-[11px]"
                                        >
                                            {cell.issuers.map((iss) => (
                                                <option key={iss.serverId} value={iss.serverId}>
                                                    #{iss.serverId} — {iss.issuerUrl}
                                                </option>
                                            ))}
                                        </select>
                                    </label>
                                )}

                                <div className="flex items-center gap-3 text-[11px]">
                                    {cell.primaryTopupUrl && (
                                        <button
                                            type="button"
                                            data-testid={`hmnn-topup-btn-${cell.networkIdHex.slice(0, 8)}`}
                                            onClick={() => void handleOpenExternalUrl(cell.primaryTopupUrl!)}
                                            className="inline-flex items-center gap-1 text-theme-primary font-semibold hover:underline cursor-pointer"
                                        >
                                            {t('settings.hmnnTopupLink')}
                                            <ExternalLink size={11} />
                                        </button>
                                    )}
                                    {cell.primaryRegisterUrl && (
                                        <button
                                            type="button"
                                            data-testid={`hmnn-register-btn-${cell.networkIdHex.slice(0, 8)}`}
                                            onClick={() => void handleOpenExternalUrl(cell.primaryRegisterUrl!)}
                                            className="inline-flex items-center gap-1 text-theme-secondary font-semibold hover:underline cursor-pointer"
                                        >
                                            {t('settings.hmnnRegisterLink')}
                                            <ExternalLink size={11} />
                                        </button>
                                    )}
                                </div>
                            </div>
                        </div>
                    ))}
                </div>
            )}

            <QrScannerModal
                isOpen={isQrScannerOpen}
                onClose={() => setIsQrScannerOpen(false)}
                onScan={handleQrScan}
            />

            <ConfirmationModal
                isOpen={pendingRemoveCell !== null}
                title={t('settings.hmnnRemoveConfirmTitle')}
                description={t('settings.hmnnRemoveConfirmDesc', {
                    name: pendingRemoveCell?.cellName ?? '',
                })}
                confirmVariant="danger"
                confirmText={t('common.remove')}
                onConfirm={() => void handleConfirmRemove()}
                onCancel={() => setPendingRemoveCell(null)}
            />
        </div>
    );
};
