// src/components/settings/sync/SyncChannelPanel.tsx
import React, { useState, useEffect, useCallback, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { AlertTriangle, KeyRound, Shield, X } from 'lucide-react';
import { ChannelSettingsState } from './syncHelpers';
import { Advanced } from '../../ui/Advanced';
import { Button } from '../../ui/Button';
import { ConfirmationModal } from '../../ui/ConfirmationModal';
import { Disclosure } from '../../ui/Disclosure';
import { TechId } from '../../ui/TechId';
import { useOptionalSession } from '../../../context/SessionContext';
import { settingsService } from '../../../services/settingsService';
import { postService } from '../../../services/postService';
import { protectCommandOptions } from '../../../services/commandPolicy';
import { APP_EVENTS } from '../../../utils/appEvents';
import { translateError } from '../../../utils/errorHelper';

const ROTATION_COOLDOWN_SECS = 600;
const RECENT_ROTATION_WARN_SECS = 30 * 86400;

export interface SyncChannelPanelProps {
    channelSettings: ChannelSettingsState;
    onChannelSettingChange: <K extends keyof ChannelSettingsState>(
        key: K,
        value: ChannelSettingsState[K]
    ) => void;
}

/**
 * Renders per-channel sync preference toggles without duplicating top-level revocation, reach, or WiFi controls.
 */
export const SyncChannelPanel: React.FC<SyncChannelPanelProps> = ({
    channelSettings,
    onChannelSettingChange,
}) => {
    const { t, i18n } = useTranslation();
    const session = useOptionalSession();
    const protectAction =
        session?.protectAction ?? (async <T,>(fn: (pwd: string | null) => Promise<T>) => fn(null));

    const [intakePolicy, setIntakePolicy] = useState<'standard' | 'strict'>('standard');
    const [mutedSenders, setMutedSenders] = useState<string[]>([]);
    const [openTokenCreatedAt, setOpenTokenCreatedAt] = useState<number | null>(null);
    const [openTokenLastRotatedAt, setOpenTokenLastRotatedAt] = useState<number | null>(null);
    const [nowSecs, setNowSecs] = useState<number>(() => Math.floor(Date.now() / 1000));
    const [confirmOpen, setConfirmOpen] = useState(false);
    const [isSavingPolicy, setIsSavingPolicy] = useState(false);
    const [busyUnmuteDid, setBusyUnmuteDid] = useState<string | null>(null);
    const [isRotatingToken, setIsRotatingToken] = useState(false);
    const [expertNotice, setExpertNotice] = useState<{
        tone: 'success' | 'warning' | 'error';
        text: string;
    } | null>(null);
    const mountedRef = useRef(true);
    const loadSeqRef = useRef(0);

    const loadExpertMailboxState = useCallback(async () => {
        const seq = ++loadSeqRef.current;
        try {
            const [cfg, inbox] = await Promise.all([
                typeof settingsService?.getConfig === 'function'
                    ? settingsService.getConfig().catch(() => null)
                    : Promise.resolve(null),
                typeof postService?.getPostInboxSummary === 'function'
                    ? postService.getPostInboxSummary().catch(() => null)
                    : Promise.resolve(null),
            ]);
            if (!mountedRef.current || seq !== loadSeqRef.current) return;
            if (cfg?.uiPreferences?.postPaymentIntakePolicy === 'strict') {
                setIntakePolicy('strict');
            } else if (cfg?.uiPreferences) {
                setIntakePolicy('standard');
            }
            if (inbox?.mutedPostSenders) {
                setMutedSenders(inbox.mutedPostSenders);
            }
            if (inbox) {
                setOpenTokenCreatedAt(
                    typeof inbox.postOpenTokenCreatedAt === 'number'
                        ? inbox.postOpenTokenCreatedAt
                        : null,
                );
                setOpenTokenLastRotatedAt(
                    typeof inbox.postOpenTokenLastRotatedAt === 'number'
                        ? inbox.postOpenTokenLastRotatedAt
                        : null,
                );
                setNowSecs(Math.floor(Date.now() / 1000));
            }
        } catch {
            // Non-blocking best-effort load for expert mailbox controls
        }
    }, []);

    useEffect(() => {
        mountedRef.current = true;
        void loadExpertMailboxState();
        const onInboxUpdated = () => {
            void loadExpertMailboxState();
        };
        window.addEventListener(APP_EVENTS.POST_INBOX_UPDATED, onInboxUpdated);
        return () => {
            mountedRef.current = false;
            window.removeEventListener(APP_EVENTS.POST_INBOX_UPDATED, onInboxUpdated);
        };
    }, [loadExpertMailboxState]);

    const cooldownRemainingSecs =
        openTokenLastRotatedAt !== null && nowSecs >= openTokenLastRotatedAt
            ? Math.max(0, ROTATION_COOLDOWN_SECS - (nowSecs - openTokenLastRotatedAt))
            : 0;
    const cooldownRemainingMins = Math.ceil(cooldownRemainingSecs / 60);
    const rotatedRecentlyDays =
        openTokenLastRotatedAt !== null &&
        nowSecs >= openTokenLastRotatedAt &&
        nowSecs - openTokenLastRotatedAt < RECENT_ROTATION_WARN_SECS
            ? Math.floor((nowSecs - openTokenLastRotatedAt) / 86400)
            : null;
    const isCooldownActive = cooldownRemainingSecs > 0;

    useEffect(() => {
        if (!isCooldownActive) return;
        const id = window.setInterval(() => {
            setNowSecs(Math.floor(Date.now() / 1000));
        }, 15_000);
        return () => window.clearInterval(id);
    }, [isCooldownActive]);

    const formatDate = (unixSecs: number): string =>
        new Intl.DateTimeFormat(i18n.language || undefined, { dateStyle: 'medium' }).format(
            new Date(unixSecs * 1000),
        );

    const handleToggleIntakePolicy = async (allowNetworkAutoAccept: boolean) => {
        const nextPolicy: 'standard' | 'strict' = allowNetworkAutoAccept ? 'standard' : 'strict';
        setIsSavingPolicy(true);
        setExpertNotice(null);
        try {
            await protectAction(async (pwd) => {
                const updated = await settingsService.patchUiPreferences(
                    { postPaymentIntakePolicy: nextPolicy },
                    pwd || undefined,
                );
                if (updated?.postPaymentIntakePolicy === 'strict') {
                    setIntakePolicy('strict');
                } else {
                    setIntakePolicy(nextPolicy);
                }
            }, protectCommandOptions('patch_ui_preferences'));
        } catch (err) {
            setExpertNotice({ tone: 'error', text: translateError(err, t) });
        } finally {
            setIsSavingPolicy(false);
        }
    };

    const handleUnmuteSender = async (senderDid: string) => {
        setBusyUnmuteDid(senderDid);
        setExpertNotice(null);
        try {
            const remaining = await protectAction(async (pwd) => {
                return await postService.unmutePostSender(senderDid, pwd || undefined);
            }, protectCommandOptions('unmute_post_sender'));
            if (Array.isArray(remaining)) {
                setMutedSenders(remaining);
            } else {
                setMutedSenders((prev) => prev.filter((d) => d !== senderDid));
            }
        } catch (err) {
            setExpertNotice({ tone: 'error', text: translateError(err, t) });
        } finally {
            setBusyUnmuteDid(null);
        }
    };

    const handleConfirmRotateOpenToken = async () => {
        setIsRotatingToken(true);
        setExpertNotice(null);
        try {
            const result = await protectAction(async (pwd) => {
                return await postService.rotatePostOpenToken(pwd || undefined);
            }, protectCommandOptions('rotate_post_open_token'));
            if (!mountedRef.current) return;
            setConfirmOpen(false);
            if (!result) return;
            setOpenTokenCreatedAt(result.updatedAt);
            setOpenTokenLastRotatedAt(result.updatedAt);
            setNowSecs(Math.floor(Date.now() / 1000));
            if (result.aclSynced) {
                setExpertNotice({
                    tone: 'success',
                    text: t(
                        'settings.postEmergencyQr.successSynced',
                        'Alter QR-Zugang sofort gesperrt und neuer Zugang erstellt. Falls du eine Visitenkarte veröffentlichst, wird sie automatisch aktualisiert.',
                    ),
                });
            } else {
                setExpertNotice({
                    tone: 'warning',
                    text: t(
                        'settings.postEmergencyQr.successOffline',
                        'Neuer QR-Zugang lokal erstellt, aber dein Online-Postfach war gerade nicht erreichbar. Die Sperre wird beim nächsten Abgleich automatisch nachgeholt.',
                    ),
                });
            }
        } catch (err) {
            if (!mountedRef.current) return;
            setConfirmOpen(false);
            const rawMsg =
                err instanceof Error
                    ? err.message
                    : typeof err === 'string'
                      ? err
                      : typeof (err as { message?: unknown })?.message === 'string'
                        ? String((err as { message: string }).message)
                        : '';
            const cooldownMatch = /POST_OPEN_TOKEN_COOLDOWN:(\d+)/.exec(rawMsg);
            if (cooldownMatch) {
                const secs = Number.parseInt(cooldownMatch[1], 10);
                const mins = Math.max(1, Math.ceil(secs / 60));
                setExpertNotice({
                    tone: 'warning',
                    text: t(
                        'settings.postEmergencyQr.cooldownNotice',
                        'Gerade erst erneuert. Bitte warte noch {{minutes}} Min., bevor du erneut sperrst.',
                        { minutes: mins },
                    ),
                });
            } else {
                setExpertNotice({ tone: 'error', text: translateError(err, t) });
            }
        } finally {
            if (mountedRef.current) {
                setIsRotatingToken(false);
            }
        }
    };

    const primaryChannels: Array<{
        key: 'postAcceptFromContacts' | 'marketSyncEnabled' | 'wotShareViaSync';
        label: string;
        desc: string;
    }> = [
        {
            key: 'postAcceptFromContacts',
            label: t('settings.syncChannelPostLabel'),
            desc: t('settings.syncChannelPostDesc'),
        },
        {
            key: 'marketSyncEnabled',
            label: t('settings.syncChannelMarketLabel'),
            desc: t('settings.syncChannelMarketDesc'),
        },
        {
            key: 'wotShareViaSync',
            label: t('settings.syncChannelWotLabel'),
            desc: t('settings.syncChannelWotDesc'),
        },
    ];

    return (
        <div className="p-4 bg-bg-app rounded-2xl border border-theme-subtle space-y-3">
            <h4 className="text-xs font-bold text-theme-secondary uppercase tracking-wider">
                {t('settings.syncChannelsTitle')}
            </h4>

            <div className="space-y-2.5 pt-1">
                {primaryChannels.map((ch, idx) => (
                    <label
                        key={ch.key}
                        className={`flex items-start gap-3 cursor-pointer group ${
                            idx > 0 ? 'pt-1 border-t border-theme-subtle/50' : ''
                        }`}
                    >
                        <input
                            type="checkbox"
                            checked={channelSettings[ch.key]}
                            onChange={(e) => onChannelSettingChange(ch.key, e.target.checked)}
                            className="mt-0.5 rounded border-theme-subtle text-theme-primary focus:ring-theme-primary"
                        />
                        <div>
                            <span className="text-xs font-bold text-theme-primary group-hover:text-theme-accent">
                                {ch.label}
                            </span>
                            <p className="text-[11px] text-theme-light mt-0.5">{ch.desc}</p>
                        </div>
                    </label>
                ))}
            </div>

            <Advanced>
                <div
                    data-testid="sync-channel-expert-mailbox"
                    className="pt-3 mt-2 border-t border-theme-subtle/70 space-y-3.5"
                >
                    <label className="flex items-start gap-3 cursor-pointer group">
                        <input
                            type="checkbox"
                            data-testid="post-intake-policy-toggle"
                            checked={intakePolicy === 'standard'}
                            disabled={isSavingPolicy}
                            onChange={(e) => void handleToggleIntakePolicy(e.target.checked)}
                            className="mt-0.5 rounded border-theme-subtle text-theme-primary focus:ring-theme-primary"
                        />
                        <div>
                            <span className="text-xs font-bold text-theme-primary flex items-center gap-1.5">
                                <Shield size={13} className="text-theme-primary" />
                                {t(
                                    'settings.postIntake.label',
                                    'Vertrauenswürdige, online geprüfte Gutscheine aus meinem Netzwerk direkt annehmen',
                                )}
                            </span>
                            <p className="text-[11px] text-theme-light mt-0.5">
                                {intakePolicy === 'standard'
                                    ? t(
                                          'settings.postIntake.standardDesc',
                                          'Aktiv: Geprüfte Zahlungen aus deiner Vertrauensliste (Online-Schutz bestätigt) werden direkt übernommen; Unbekannte landen ruhig in der Eingangs-Prüfung.',
                                      )
                                    : t(
                                          'settings.postIntake.strictDesc',
                                          'Aus (Streng): Nur direkte Kontakte direkt annehmen (alles andere zuerst prüfen).',
                                      )}
                            </p>
                        </div>
                    </label>

                    <div className="pt-2 border-t border-theme-subtle/50 space-y-2">
                        <h5 className="text-[11px] font-bold text-theme-secondary uppercase tracking-wider">
                            {t('settings.mutedSenders.title', 'Stummgeschaltete Absender')} ({mutedSenders.length})
                        </h5>
                        {mutedSenders.length === 0 ? (
                            <p className="text-[11px] text-theme-light">
                                {t('settings.mutedSenders.empty', 'Aktuell sind keine Absender stummgeschaltet.')}
                            </p>
                        ) : (
                            <div className="space-y-1.5" data-testid="muted-post-senders-list">
                                {mutedSenders.map((did) => (
                                    <div
                                        key={did}
                                        className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-xl bg-white border border-theme-subtle/60 text-xs"
                                    >
                                        <TechId value={did} kind="did" />
                                        <Button
                                            type="button"
                                            variant="outline"
                                            size="xs"
                                            disabled={busyUnmuteDid === did}
                                            data-testid={`unmute-post-sender-${did}`}
                                            onClick={() => void handleUnmuteSender(did)}
                                            className="gap-1 shrink-0"
                                        >
                                            <X size={12} />
                                            <span>{t('settings.mutedSenders.unmuteBtn', 'Aufheben')}</span>
                                        </Button>
                                    </div>
                                ))}
                            </div>
                        )}
                    </div>

                    <div className="pt-2 border-t border-theme-subtle/50 space-y-2">
                        <Disclosure
                            defaultOpen={false}
                            icon={<KeyRound size={14} className="text-red-600" />}
                            title={
                                <span className="text-[11px] font-bold text-theme-primary uppercase tracking-wider">
                                    {t(
                                        'settings.postEmergencyQr.title',
                                        'Notfall: Öffentlichen QR-Zugang bei Spam sperren',
                                    )}
                                </span>
                            }
                            toggleTestId="emergency-qr-reset-toggle"
                            contentTestId="emergency-qr-reset-content"
                            className="border border-red-200/70 rounded-xl bg-red-50/30"
                            buttonClassName="px-3 py-2"
                            contentClassName="px-3 pb-3 space-y-2.5"
                        >
                            <p className="text-[11px] text-theme-secondary leading-relaxed">
                                {t(
                                    'settings.postEmergencyQr.desc',
                                    'Dein öffentlicher QR-Zugang steckt in deinem geteilten QR-Code und auf deiner Visitenkarte, damit dir auch Fremde schreiben oder zahlen können. Nutze diese Sperre nur im Notfall bei Spam über einen öffentlich geteilten QR-Code — für einzelne störende Personen reicht das Stummschalten oben.',
                                )}
                            </p>
                            <p className="text-[11px] text-theme-light leading-relaxed">
                                {t(
                                    'settings.postEmergencyQr.effects',
                                    'Danach funktionieren bisher gedruckte oder weitergeleitete QR-Codes für Fremde sofort nicht mehr. Deine veröffentlichte Visitenkarte wird automatisch erneuert; bestehende Kontakte bleiben ganz normal erreichbar.',
                                )}
                            </p>

                            {openTokenCreatedAt !== null && (
                                <p
                                    data-testid="emergency-qr-active-since"
                                    className="text-[11px] font-medium text-theme-secondary"
                                >
                                    {t(
                                        'settings.postEmergencyQr.activeSince',
                                        'Aktueller QR-Zugang aktiv seit: {{date}}',
                                        { date: formatDate(openTokenCreatedAt) },
                                    )}
                                </p>
                            )}

                            {rotatedRecentlyDays !== null && (
                                <div
                                    data-testid="emergency-qr-recent-warning"
                                    className="flex items-start gap-2 p-2.5 rounded-lg bg-amber-50 border border-amber-200 text-[11px] text-amber-900"
                                >
                                    <AlertTriangle size={14} className="shrink-0 mt-0.5 text-amber-600" />
                                    <span>
                                        {rotatedRecentlyDays === 0
                                            ? t(
                                                  'settings.postEmergencyQr.recentWarningToday',
                                                  'Du hast den QR-Zugang bereits heute erneuert. Häufiges Zurücksetzen macht kürzlich geteilte QR-Codes ungültig.',
                                              )
                                            : t(
                                                  'settings.postEmergencyQr.recentWarningDays',
                                                  'Du hast den QR-Zugang erst vor {{days}} Tagen erneuert. Häufiges Zurücksetzen macht kürzlich geteilte QR-Codes ungültig.',
                                                  { days: rotatedRecentlyDays },
                                              )}
                                    </span>
                                </div>
                            )}

                            <div className="pt-1 flex flex-col gap-1.5 items-start">
                                <Button
                                    type="button"
                                    variant="danger"
                                    size="xs"
                                    disabled={isRotatingToken || cooldownRemainingSecs > 0}
                                    data-testid="open-emergency-qr-reset-modal-btn"
                                    onClick={() => {
                                        setExpertNotice(null);
                                        setConfirmOpen(true);
                                    }}
                                    className="gap-1.5"
                                >
                                    <KeyRound size={12} />
                                    <span>
                                        {t(
                                            'settings.postEmergencyQr.actionBtn',
                                            'Alten QR-Zugang sperren & neu erstellen',
                                        )}
                                    </span>
                                </Button>

                                {cooldownRemainingSecs > 0 && (
                                    <p
                                        data-testid="emergency-qr-cooldown-notice"
                                        className="text-[11px] text-theme-light"
                                    >
                                        {t(
                                            'settings.postEmergencyQr.cooldownNotice',
                                            'Gerade erst erneuert. Bitte warte noch {{minutes}} Min., bevor du erneut sperrst.',
                                            { minutes: cooldownRemainingMins },
                                        )}
                                    </p>
                                )}
                            </div>
                        </Disclosure>

                        {expertNotice && (
                            <p
                                data-testid="post-mailbox-expert-notice"
                                className={`text-[11px] font-medium ${
                                    expertNotice.tone === 'success'
                                        ? 'text-emerald-700'
                                        : expertNotice.tone === 'warning'
                                          ? 'text-amber-700'
                                          : 'text-red-700'
                                }`}
                            >
                                {expertNotice.text}
                            </p>
                        )}
                    </div>
                </div>
            </Advanced>

            <ConfirmationModal
                isOpen={confirmOpen}
                title={t(
                    'settings.postEmergencyQr.confirmTitle',
                    'Bisherige QR-Codes sofort sperren?',
                )}
                description={t(
                    'settings.postEmergencyQr.confirmDesc',
                    'Alle bisher gedruckten oder geteilten QR-Codes funktionieren für neue, unbekannte Kontakte sofort nicht mehr. Bestehende Kontakte bleiben erreichbar und deine veröffentlichte Visitenkarte wird automatisch aktualisiert.',
                )}
                confirmVariant="danger"
                confirmText={t(
                    'settings.postEmergencyQr.confirmBtn',
                    'Jetzt sperren & erneuern',
                )}
                cancelText={t('common.cancel', 'Abbrechen')}
                isProcessing={isRotatingToken}
                onCancel={() => setConfirmOpen(false)}
                onConfirm={() => void handleConfirmRotateOpenToken()}
            >
                {rotatedRecentlyDays !== null && (
                    <div
                        data-testid="emergency-qr-modal-recent-warning"
                        className="flex items-start gap-2 p-3 rounded-xl bg-amber-50 border border-amber-200 text-xs text-amber-900"
                    >
                        <AlertTriangle size={16} className="shrink-0 mt-0.5 text-amber-600" />
                        <span>
                            {rotatedRecentlyDays === 0
                                ? t(
                                      'settings.postEmergencyQr.recentWarningToday',
                                      'Du hast den QR-Zugang bereits heute erneuert. Häufiges Zurücksetzen macht kürzlich geteilte QR-Codes ungültig.',
                                  )
                                : t(
                                      'settings.postEmergencyQr.recentWarningDays',
                                      'Du hast den QR-Zugang erst vor {{days}} Tagen erneuert. Häufiges Zurücksetzen macht kürzlich geteilte QR-Codes ungültig.',
                                      { days: rotatedRecentlyDays },
                                  )}
                        </span>
                    </div>
                )}
            </ConfirmationModal>
        </div>
    );
};
