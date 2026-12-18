// src/components/settings/sync/SyncChannelPanel.tsx
import React, { useState, useEffect, useCallback, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { KeyRound, RefreshCw, Shield, X } from 'lucide-react';
import { ChannelSettingsState } from './syncHelpers';
import { Advanced } from '../../ui/Advanced';
import { Button } from '../../ui/Button';
import { TechId } from '../../ui/TechId';
import { useOptionalSession } from '../../../context/SessionContext';
import { settingsService } from '../../../services/settingsService';
import { postService } from '../../../services/postService';
import { protectCommandOptions } from '../../../services/commandPolicy';
import { APP_EVENTS } from '../../../utils/appEvents';
import { translateError } from '../../../utils/errorHelper';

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
    const { t } = useTranslation();
    const session = useOptionalSession();
    const protectAction =
        session?.protectAction ?? (async <T,>(fn: (pwd: string | null) => Promise<T>) => fn(null));

    const [intakePolicy, setIntakePolicy] = useState<'standard' | 'strict'>('standard');
    const [mutedSenders, setMutedSenders] = useState<string[]>([]);
    const [dropPrevOpenToken, setDropPrevOpenToken] = useState(false);
    const [isSavingPolicy, setIsSavingPolicy] = useState(false);
    const [busyUnmuteDid, setBusyUnmuteDid] = useState<string | null>(null);
    const [isRotatingKeys, setIsRotatingKeys] = useState(false);
    const [expertNotice, setExpertNotice] = useState<string | null>(null);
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
            setExpertNotice(translateError(err, t));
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
            setExpertNotice(translateError(err, t));
        } finally {
            setBusyUnmuteDid(null);
        }
    };

    const handleRotateKeys = async (rotateSalt: boolean, rotateOpenToken: boolean) => {
        setIsRotatingKeys(true);
        setExpertNotice(null);
        try {
            await protectAction(async (pwd) => {
                await postService.rotatePostInboxKeys(
                    rotateSalt,
                    rotateOpenToken,
                    rotateOpenToken ? dropPrevOpenToken : false,
                    pwd || undefined,
                );
            }, protectCommandOptions('rotate_post_inbox_keys'));
            setExpertNotice(
                rotateSalt
                    ? t('settings.postKeys.saltRotated', 'Briefkasten-Salt erneuert und geschützt aktualisiert.')
                    : t('settings.postKeys.tokenRotated', 'QR- und Visitenkarten-Token rotiert.'),
            );
        } catch (err) {
            setExpertNotice(translateError(err, t));
        } finally {
            setIsRotatingKeys(false);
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
                        <div className="flex items-center justify-between gap-2">
                            <span className="text-[11px] font-bold text-theme-secondary uppercase tracking-wider flex items-center gap-1.5">
                                <KeyRound size={12} />
                                {t('settings.postKeys.title', 'Briefkasten-Schlüssel erneuern')}
                            </span>
                        </div>
                        <p className="text-[11px] text-theme-light">
                            {t(
                                'settings.postKeys.desc',
                                'Erneuert den Einwurf-Schutz bei deinem Online-Postfach. Bestehende Kontakte rufen den neuen Stand automatisch ab.',
                            )}
                        </p>
                        <label className="flex items-center gap-2 text-[11px] text-theme-secondary cursor-pointer">
                            <input
                                type="checkbox"
                                data-testid="drop-previous-open-token-checkbox"
                                checked={dropPrevOpenToken}
                                disabled={isRotatingKeys}
                                onChange={(e) => setDropPrevOpenToken(e.target.checked)}
                                className="rounded border-theme-subtle text-theme-primary focus:ring-theme-primary"
                            />
                            <span>
                                {t(
                                    'settings.postKeys.dropPreviousToken',
                                    'Alten QR-Token sofort sperren (ohne Übergangsfrist)',
                                )}
                            </span>
                        </label>
                        <div className="flex flex-wrap gap-2">
                            <Button
                                type="button"
                                variant="outline"
                                size="xs"
                                disabled={isRotatingKeys}
                                data-testid="rotate-post-salt-btn"
                                onClick={() => void handleRotateKeys(true, false)}
                                className="gap-1.5"
                            >
                                <RefreshCw size={12} className={isRotatingKeys ? 'animate-spin' : ''} />
                                <span>{t('settings.postKeys.rotateSaltBtn', 'Salt erneuern')}</span>
                            </Button>
                            <Button
                                type="button"
                                variant="outline"
                                size="xs"
                                disabled={isRotatingKeys}
                                data-testid="rotate-post-token-btn"
                                onClick={() => void handleRotateKeys(false, true)}
                                className="gap-1.5"
                            >
                                <KeyRound size={12} />
                                <span>{t('settings.postKeys.rotateTokenBtn', 'QR-/Karten-Token rotieren')}</span>
                            </Button>
                        </div>
                        {expertNotice && (
                            <p
                                data-testid="post-mailbox-expert-notice"
                                className="text-[11px] font-medium text-theme-primary"
                            >
                                {expertNotice}
                            </p>
                        )}
                    </div>
                </div>
            </Advanced>
        </div>
    );
};
