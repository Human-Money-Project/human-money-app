import { useState, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { voucherService, SigningRequestConfig } from "../../services/voucherService";
import { postService } from "../../services/postService";
import { marketService } from "../../services/marketService";
import { settingsService } from "../../services/settingsService";
import { contactService } from "../../services/contactService";
import { logger } from "../../utils/log";
import { translateError, translateErrorList } from "../../utils/errorHelper";
import { ConfirmationModal } from "../ui/ConfirmationModal";
import { Button } from "../ui/Button";
import { Disclosure } from "../ui/Disclosure";
import { TechId } from "../ui/TechId";
import { AppConfigDto, Contact } from "../../types";
import { canNativeShareFile, shareOrSaveBytes } from "../../utils/fileIo";
import { normalizeUserIdInput, parseHumocoInput } from "../../utils/humocoUri";
import { findContactByDid, isSameIdentity } from "../../utils/userIdHelper";
import { hasContactPostSync, hasLocalPostSync } from "../../utils/syncCapability";
import { RefreshCw, UploadCloud, CheckCircle2 } from "lucide-react";
import { formatSentAge } from "./SignatureRequestBanner";

/**
 * Builds a collision-safe `.ask` default filename, adding a sanitized target contact
 * or DID suffix so Android SAF does not create broken `.ask (1)` duplicates across guarantors.
 */
export function buildSigningRequestFilename(
    voucherId: string,
    targetDid?: string | null,
    contactName?: string | null,
): string {
    const shortVoucher = voucherId.slice(0, 8);
    if (!targetDid) {
        return `signature-request-${shortVoucher}.ask`;
    }
    const asciiSource = (contactName ?? '')
        .normalize('NFKD')
        .replace(/[\u0300-\u036f]/g, '')
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, '-')
        .replace(/^-+|-+$/g, '')
        .slice(0, 24)
        .replace(/-+$/g, '');
    const didFallback = targetDid.replace(/[^a-zA-Z0-9]/g, '').slice(-6).toLowerCase();
    const suffix =
        asciiSource && didFallback
            ? `${asciiSource}-${didFallback}`
            : asciiSource || didFallback;
    return suffix
        ? `signature-request-${shortVoucher}-${suffix}.ask`
        : `signature-request-${shortVoucher}.ask`;
}

interface ExportSigningRequestModalProps {
    isOpen: boolean;
    voucherId: string;
    trackingVoucherId?: string;
    alreadySignedDids?: string[];
    onClose: () => void;
    config: AppConfigDto | null;
    protectAction: <T>(action: (password: string | null) => Promise<T>) => Promise<T | void>;
    onConfigRefresh: (config: AppConfigDto) => void;
    contacts?: Contact[];
    onSuccess?: (result: { path?: string | null; shared?: boolean; downloaded?: boolean }) => void;
    missingSignaturesSummary?: string | null;
}

export function ExportSigningRequestModal({
    isOpen,
    voucherId,
    trackingVoucherId,
    alreadySignedDids,
    onClose,
    config,
    protectAction,
    onConfigRefresh,
    contacts,
    onSuccess,
    missingSignaturesSummary,
}: ExportSigningRequestModalProps) {
    const effectiveTrackingId = trackingVoucherId || voucherId;
    const { t } = useTranslation();
    const [recipientId, setRecipientId] = useState("");
    const [fileOnlyMode, setFileOnlyMode] = useState(false);
    const [protectWithPassword, setProtectWithPassword] = useState(false);
    const encryptToDid = !fileOnlyMode;
    const [exportPassword, setExportPassword] = useState("");
    const [exportPasswordConfirm, setExportPasswordConfirm] = useState("");
    const [showExportPassword, setShowExportPassword] = useState(false);
    const [isExporting, setIsExporting] = useState(false);
    const [isSendingViaPost, setIsSendingViaPost] = useState(false);
    const [isResolvingCard, setIsResolvingCard] = useState(false);
    const [postSuccessMsg, setPostSuccessMsg] = useState("");
    const [exportError, setExportError] = useState("");
    const [availableContacts, setAvailableContacts] = useState<Contact[]>(contacts || []);
    const [hasOwnSync, setHasOwnSync] = useState(false);
    const [showManualInput, setShowManualInput] = useState(false);
    const [sentRequests, setSentRequests] = useState<Array<{ recipientDid: string; sentAt: number; channel: 'postbox' | 'file' }>>([]);
    const isMountedRef = useRef(true);
    const cardResolveGenRef = useRef(0);
    const postSendGenRef = useRef(0);

    useEffect(() => {
        isMountedRef.current = true;
        return () => {
            isMountedRef.current = false;
            cardResolveGenRef.current += 1;
            postSendGenRef.current += 1;
        };
    }, []);

    useEffect(() => {
        if (!isOpen) {
            cardResolveGenRef.current += 1;
            postSendGenRef.current += 1;
            setIsResolvingCard(false);
            setIsSendingViaPost(false);
            setSentRequests([]);
            return;
        }
        let cancelled = false;
        setSentRequests([]);
        if (typeof marketService?.getSyncOverviewStatus === 'function') {
            Promise.resolve(marketService.getSyncOverviewStatus())
                .then((overview) => {
                    if (!cancelled && isMountedRef.current) {
                        setHasOwnSync(Boolean(overview?.hasOwnSync));
                    }
                })
                .catch(() => {});
        }
        if (typeof postService?.getSentSignRequests === 'function' && effectiveTrackingId) {
            Promise.resolve(postService.getSentSignRequests(effectiveTrackingId))
                .then((rows) => {
                    if (!cancelled && isMountedRef.current) {
                        setSentRequests(Array.isArray(rows) ? rows : []);
                    }
                })
                .catch(() => {});
        }
        return () => {
            cancelled = true;
        };
    }, [isOpen, effectiveTrackingId]);

    useEffect(() => {
        if (contacts && contacts.length > 0) {
            setAvailableContacts(contacts);
        } else if (isOpen) {
            contactService.getContacts()
                .then(setAvailableContacts)
                .catch(() => {});
        }
    }, [contacts, isOpen]);

    const resolveTargetRecipientId = async (raw: string): Promise<string | null> => {
        const parsed = parseHumocoInput(raw);
        if (parsed?.kind === 'card') {
            const resolved = await marketService.resolveCardRecipient(parsed.payload);
            return resolved.recipientId;
        }
        return normalizeUserIdInput(raw) ?? (raw.trim() || null);
    };

    const handleExportSigningRequest = async () => {
        if (!voucherId || isResolvingCard) return;
        setIsExporting(true);
        setExportError("");
        try {
            let requestConfig: SigningRequestConfig;
            let resolvedTargetDid: string | null = null;
            if (encryptToDid) {
                const normalizedDid = await resolveTargetRecipientId(recipientId);
                if (!normalizedDid) {
                    setExportError(t('voucher.errorEnterRecipientDid'));
                    setIsExporting(false);
                    return;
                }
                resolvedTargetDid = normalizedDid;
                requestConfig = { type: "TargetDid", value: [normalizedDid, "TrialDecryption"] };
            } else if (protectWithPassword) {
                if (!exportPassword) {
                    setExportError(t('voucher.errorEnterPassword'));
                    setIsExporting(false);
                    return;
                }
                if (!exportPasswordConfirm) {
                    setExportError(t('voucher.export.errorNoConfirm'));
                    setIsExporting(false);
                    return;
                }
                if (exportPassword !== exportPasswordConfirm) {
                    setExportError(t('voucher.export.errorPasswordMismatch'));
                    setIsExporting(false);
                    return;
                }
                requestConfig = { type: "Password", value: exportPassword };
            } else {
                requestConfig = { type: "Cleartext" };
            }

            const bundleBytes = await protectAction(async (pwd) => {
                return await voucherService.createSigningRequest(voucherId, requestConfig, pwd || undefined);
            });
            if (!bundleBytes) return;

            const matchedContact = resolvedTargetDid
                ? findContactByDid(availableContacts, resolvedTargetDid)
                : undefined;
            const contactLabel = matchedContact
                ? [matchedContact.profile?.firstName, matchedContact.profile?.lastName]
                      .filter((s) => typeof s === 'string' && s.trim().length > 0)
                      .join(' ') ||
                  matchedContact.profile?.organization?.trim() ||
                  null
                : null;

            const saved = await shareOrSaveBytes(bundleBytes, {
                defaultFilename: buildSigningRequestFilename(voucherId, resolvedTargetDid, contactLabel),
                filters: [
                    { name: t('voucher.export.fileFilter'), extensions: ['ask'] },
                    { name: t('voucher.export.allFiles'), extensions: ['*'] }
                ],
                uiPreferences: config?.uiPreferences,
                protectAction,
                preferShare: canNativeShareFile(),
            });

            if (saved) {
                if (saved.path && config) {
                    const freshConfig = await settingsService.getConfig().catch(() => null);
                    if (freshConfig) {
                        onConfigRefresh(freshConfig);
                    }
                }

                if (saved.path || saved.shared || saved.downloaded) {
                    if (resolvedTargetDid && typeof postService?.recordSentSignRequest === 'function' && effectiveTrackingId) {
                        void postService
                            .recordSentSignRequest(effectiveTrackingId, resolvedTargetDid, 'file')
                            .catch(() => {});
                    }
                    if (onSuccess) {
                        onSuccess({
                            path: saved.path ?? null,
                            shared: saved.shared,
                            downloaded: saved.downloaded,
                        });
                    }
                }

                resetAndClose();
            }
        } catch (e) {
            const msg = t('voucher.export.failed', { error: translateError(e, t) });
            logger.error(msg);
            setExportError(msg);
        } finally {
            setIsExporting(false);
        }
    };

    const handleSendSigningRequestViaPost = async () => {
        if (!voucherId || isResolvingCard) return;
        const sendGen = ++postSendGenRef.current;
        let normalizedDid: string | null = null;
        try {
            normalizedDid = await resolveTargetRecipientId(recipientId);
        } catch (e) {
            if (!isMountedRef.current || postSendGenRef.current !== sendGen) return;
            setExportError(translateError(e, t));
            return;
        }
        if (!isMountedRef.current || postSendGenRef.current !== sendGen) return;
        if (!normalizedDid) {
            setExportError(t('voucher.errorEnterRecipientDid'));
            return;
        }
        setIsSendingViaPost(true);
        setExportError("");
        setPostSuccessMsg("");
        try {
            const config: SigningRequestConfig = {
                type: "TargetDid",
                value: [normalizedDid, "TrialDecryption"]
            };
            const bundleBytes = await protectAction(async (pwd) => {
                return await voucherService.createSigningRequest(voucherId, config, pwd || undefined);
            });
            if (!bundleBytes || !isMountedRef.current || postSendGenRef.current !== sendGen) return;
            const res = await protectAction(async (pwd) => {
                return await postService.sendSigningRequestViaPost(
                    normalizedDid,
                    bundleBytes,
                    pwd || undefined,
                    effectiveTrackingId,
                );
            });
            if (!isMountedRef.current || postSendGenRef.current !== sendGen) return;
            const recipientDelivered = res?.recipientDepositedTo ?? 0;
            if (recipientDelivered > 0) {
                setSentRequests((prev) => [
                    { recipientDid: normalizedDid, sentAt: Math.floor(Date.now() / 1000), channel: 'postbox' },
                    ...prev.filter((r) => !isSameIdentity(r.recipientDid, normalizedDid)),
                ]);
                setPostSuccessMsg(t('voucher.signRequest.sentViaPostSuccess', { count: recipientDelivered }));
            } else if (res && res.errors && res.errors.length > 0) {
                setExportError(translateErrorList(res.errors, t, '; '));
            } else {
                setExportError(t('voucher.signRequest.sentViaPostZeroSyncs'));
            }
        } catch (e) {
            if (!isMountedRef.current || postSendGenRef.current !== sendGen) return;
            setExportError(translateError(e, t));
        } finally {
            if (isMountedRef.current && postSendGenRef.current === sendGen) {
                setIsSendingViaPost(false);
            }
        }
    };

    const resetAndClose = () => {
        cardResolveGenRef.current += 1;
        postSendGenRef.current += 1;
        setIsResolvingCard(false);
        setIsSendingViaPost(false);
        setRecipientId("");
        setFileOnlyMode(false);
        setProtectWithPassword(false);
        setExportPassword("");
        setExportPasswordConfirm("");
        setExportError("");
        setPostSuccessMsg("");
        setShowManualInput(false);
        setSentRequests([]);
        onClose();
    };

    const getContactBaseName = (c: Contact): string =>
        [c.profile?.firstName, c.profile?.lastName]
            .filter((s): s is string => typeof s === 'string' && s.trim().length > 0)
            .join(' ')
            .trim() ||
        c.profile?.organization?.trim() ||
        '';

    const contactNameCounts = new Map<string, number>();
    const contactNameCityCounts = new Map<string, number>();
    for (const c of availableContacts) {
        const base = getContactBaseName(c).toLowerCase();
        if (base) {
            contactNameCounts.set(base, (contactNameCounts.get(base) ?? 0) + 1);
            const city = c.profile?.address?.city?.trim().toLowerCase() ?? '';
            const pairKey = `${base}\x00${city}`;
            contactNameCityCounts.set(pairKey, (contactNameCityCounts.get(pairKey) ?? 0) + 1);
        }
    }

    const isAlreadySigned = (did: string): boolean =>
        (alreadySignedDids ?? []).some((s) => isSameIdentity(s, did));

    const findSentEntry = (did: string) => {
        if (!did || isAlreadySigned(did)) return undefined;
        return sentRequests.find((r) => isSameIdentity(r.recipientDid, did));
    };

    const formatContactOptionLabel = (c: Contact): string => {
        const base = getContactBaseName(c);
        const suffix = `…${c.did.slice(-6)}`;
        let label = base;
        if (!base) {
            label = `${t('contacts.unknownPerson', 'Unbekannte Person')} (${suffix})`;
        } else if ((contactNameCounts.get(base.toLowerCase()) ?? 0) > 1) {
            const city = c.profile?.address?.city?.trim();
            if (city) {
                const pairKey = `${base.toLowerCase()}\x00${city.toLowerCase()}`;
                label = (contactNameCityCounts.get(pairKey) ?? 0) > 1
                    ? `${base} (${city}, ${suffix})`
                    : `${base} (${city})`;
            } else {
                label = `${base} (${suffix})`;
            }
        }
        if (isAlreadySigned(c.did)) {
            return `${label} (${t('voucher.signRequest.alreadySignedTag', 'bereits unterschrieben')})`;
        }
        const sent = findSentEntry(c.did);
        if (sent) {
            const tag = sent.channel === 'postbox'
                ? t('voucher.signRequest.requestedTag', 'angefragt')
                : t('voucher.signRequest.exportedTag', 'exportiert');
            return `${label} (${tag}, ${formatSentAge(sent.sentAt, t)})`;
        }
        return label;
    };

    const normalizedRecipientForHint = recipientId.trim()
        ? (normalizeUserIdInput(recipientId) ?? recipientId.trim())
        : '';
    const selectedSentEntry = normalizedRecipientForHint
        ? findSentEntry(normalizedRecipientForHint)
        : undefined;

    const matchedContactForPost = recipientId.trim()
        ? findContactByDid(availableContacts, recipientId)
        : undefined;
    const isSelectedAlreadySigned = Boolean(
        normalizedRecipientForHint && isAlreadySigned(normalizedRecipientForHint),
    );
    const shouldShowManualDidInput =
        availableContacts.length === 0 ||
        showManualInput ||
        (Boolean(recipientId.trim()) && !matchedContactForPost);
    const hasKnownSyncCapability =
        config === null
            ? true
            : matchedContactForPost
              ? hasContactPostSync(matchedContactForPost)
              : hasLocalPostSync(config, hasOwnSync);
    const isPostButtonActive = Boolean(
        encryptToDid && recipientId.trim() && hasKnownSyncCapability && !isSelectedAlreadySigned,
    );
    const fileConfirmLabel = canNativeShareFile()
        ? t('voucher.export.shareRequest')
        : t('voucher.export.saveFileRequest');
    const isPostSuccess = Boolean(postSuccessMsg);

    return (
        <ConfirmationModal
            isOpen={isOpen}
            title={t('voucher.export.title')}
            description={
                isPostSuccess ? (
                    <div
                        data-testid="signing-request-post-success"
                        className="p-4 bg-emerald-50 text-emerald-800 rounded-xl text-sm font-bold border border-emerald-200 flex items-center gap-3 animate-in fade-in"
                    >
                        <CheckCircle2 size={20} className="shrink-0 text-emerald-600" />
                        <span>{postSuccessMsg}</span>
                    </div>
                ) : (
                <div className="space-y-5 pt-2">
                    {missingSignaturesSummary && (
                        <div
                            data-testid="export-missing-signatures-summary"
                            className="px-3.5 py-2.5 rounded-xl bg-amber-50/80 border border-amber-200 text-xs font-semibold text-amber-900"
                        >
                            {t('voucher.signRequest.missingSummaryLabel', { summary: missingSignaturesSummary })}
                        </div>
                    )}

                    {!fileOnlyMode && (
                        <div className="space-y-3 animate-in slide-in-from-top-2 duration-300">
                            {availableContacts.length > 0 && (
                                <div className="space-y-1">
                                    <label className="text-[10px] font-black text-theme-light uppercase tracking-widest px-1">
                                        {t('voucher.export.selectFromContacts')}
                                    </label>
                                    <select
                                        data-testid="signing-request-contact-select"
                                        className="w-full px-4 py-2.5 border border-theme-subtle rounded-xl bg-bg-input text-theme-primary focus:outline-none focus:ring-2 focus:ring-theme-primary/20 text-xs font-semibold"
                                        value={matchedContactForPost?.did || ""}
                                        onChange={(e) => {
                                            cardResolveGenRef.current += 1;
                                            setIsResolvingCard(false);
                                            setExportError("");
                                            if (e.target.value) {
                                                setShowManualInput(false);
                                                setRecipientId(e.target.value);
                                            } else {
                                                setRecipientId("");
                                            }
                                        }}
                                    >
                                        <option value="">{t('voucher.export.chooseContactPlaceholder')}</option>
                                        {availableContacts.map((c) => (
                                            <option key={c.did} value={c.did}>
                                                {formatContactOptionLabel(c)}
                                            </option>
                                        ))}
                                    </select>
                                </div>
                            )}
                            {availableContacts.length > 0 && !shouldShowManualDidInput && !matchedContactForPost && (
                                <button
                                    type="button"
                                    data-testid="signing-request-manual-toggle"
                                    onClick={() => setShowManualInput(true)}
                                    className="text-[11px] font-semibold text-theme-light hover:text-theme-primary underline underline-offset-2 px-1 cursor-pointer transition-colors"
                                >
                                    {t('voucher.export.manualSignerToggle')}
                                </button>
                            )}
                            {shouldShowManualDidInput && (
                                <div className="space-y-1">
                                    <label className="text-[10px] font-black text-theme-light uppercase tracking-widest px-1">
                                        {t('voucher.export.signerDid')}
                                    </label>
                                    <input
                                        type="text"
                                        data-testid="signing-request-manual-input"
                                        value={recipientId}
                                        onChange={(e) => {
                                            const rawVal = e.target.value;
                                            const parsed = parseHumocoInput(rawVal);
                                            if (parsed?.kind === 'card') {
                                                const resolveGen = ++cardResolveGenRef.current;
                                                setRecipientId(rawVal);
                                                setIsResolvingCard(true);
                                                setExportError("");
                                                void marketService
                                                    .resolveCardRecipient(parsed.payload)
                                                    .then((resolved) => {
                                                        if (!isMountedRef.current || cardResolveGenRef.current !== resolveGen) {
                                                            return;
                                                        }
                                                        setExportError("");
                                                        setRecipientId(resolved.recipientId);
                                                    })
                                                    .catch((err) => {
                                                        if (!isMountedRef.current || cardResolveGenRef.current !== resolveGen) {
                                                            return;
                                                        }
                                                        setExportError(translateError(err, t));
                                                    })
                                                    .finally(() => {
                                                        if (isMountedRef.current && cardResolveGenRef.current === resolveGen) {
                                                            setIsResolvingCard(false);
                                                        }
                                                    });
                                                return;
                                            }
                                            cardResolveGenRef.current += 1;
                                            setIsResolvingCard(false);
                                            const normalized = normalizeUserIdInput(rawVal);
                                            setRecipientId(normalized ?? rawVal);
                                        }}
                                        placeholder={t('voucher.export.pasteCardPlaceholder')}
                                        className="w-full px-4 py-3 border border-theme-subtle rounded-xl bg-bg-input text-theme-primary focus:outline-none focus:ring-2 focus:ring-theme-primary/20 focus:border-theme-primary shadow-inner-soft transition-all"
                                    />
                                    {availableContacts.length === 0 && (
                                        <p className="text-[11px] text-theme-light px-1">
                                            {t('voucher.export.emptyContactsHint')}
                                        </p>
                                    )}
                                </div>
                            )}
                            {normalizedRecipientForHint && !isResolvingCard && (
                                <div
                                    data-testid="signing-request-recipient-preview"
                                    className="flex flex-col px-3 py-2 rounded-xl bg-slate-50 border border-theme-subtle/70"
                                >
                                    <span className="text-xs font-bold text-theme-primary truncate">
                                        {matchedContactForPost
                                            ? getContactBaseName(matchedContactForPost) ||
                                              t('contacts.unknownPerson', 'Unbekannte Person')
                                            : t('contacts.unknownPerson', 'Unbekannte Person')}
                                    </span>
                                    <TechId value={normalizedRecipientForHint} kind="did" compact className="mt-0.5 self-start" />
                                </div>
                            )}

                            {recipientId.trim() && (
                                <div className="pt-2 space-y-1.5">
                                    {isSelectedAlreadySigned ? (
                                        <p
                                            data-testid="signing-request-already-signed-hint"
                                            className="text-[11px] font-medium text-amber-800 bg-amber-50 border border-amber-200 rounded-lg px-2.5 py-1.5"
                                        >
                                            {t('voucher.signRequest.alreadySignedRecipientHint')}
                                        </p>
                                    ) : hasKnownSyncCapability ? (
                                        <>
                                            {selectedSentEntry && (
                                                <p
                                                    data-testid="signing-request-already-sent-hint"
                                                    className="text-[11px] font-medium text-amber-800 bg-amber-50 border border-amber-200 rounded-lg px-2.5 py-1.5"
                                                >
                                                    {selectedSentEntry.channel === 'postbox'
                                                        ? t('voucher.signRequest.alreadyRequestedHint', {
                                                              age: formatSentAge(selectedSentEntry.sentAt, t),
                                                              defaultValue: `Bereits über das Postfach angefragt (${formatSentAge(selectedSentEntry.sentAt, t)}). Erneutes Senden aktualisiert die Anfrage.`,
                                                          })
                                                        : t('voucher.signRequest.alreadyExportedHint', {
                                                              age: formatSentAge(selectedSentEntry.sentAt, t),
                                                              defaultValue: `Für diesen Kontakt wurde bereits eine Datei exportiert (${formatSentAge(selectedSentEntry.sentAt, t)}).`,
                                                          })}
                                                </p>
                                            )}
                                            <Button
                                                type="button"
                                                variant="primary"
                                                disabled={isResolvingCard || isSendingViaPost || isExporting}
                                                onClick={handleSendSigningRequestViaPost}
                                                data-testid="send-signing-request-post-button"
                                                className="w-full gap-2 text-xs font-bold py-3 rounded-xl shadow-sm"
                                            >
                                                {isSendingViaPost ? <RefreshCw size={14} className="animate-spin" /> : <UploadCloud size={14} />}
                                                {isSendingViaPost
                                                    ? t('voucher.signRequest.sendingViaPost')
                                                    : selectedSentEntry?.channel === 'postbox'
                                                    ? t('voucher.signRequest.resendViaPostButton', 'Erneut über Postfach senden')
                                                    : t('voucher.signRequest.sendViaPostButton')}
                                            </Button>
                                        </>
                                    ) : (
                                        <p className="text-[11px] text-theme-light leading-snug px-1">
                                            {t('voucher.signRequest.sentViaPostZeroSyncs')}
                                        </p>
                                    )}
                                </div>
                            )}
                        </div>
                    )}

                    <Disclosure
                        title={t('voucher.export.fileWithoutContactTitle')}
                        open={fileOnlyMode}
                        onOpenChange={(open) => {
                            setFileOnlyMode(open);
                            setExportError("");
                        }}
                        toggleTestId="export-file-without-contact-toggle"
                        contentTestId="export-file-without-contact-content"
                        className="border border-theme-subtle rounded-2xl overflow-hidden bg-white/50"
                        buttonClassName="w-full flex items-center justify-between gap-3 p-3.5 bg-slate-50/70 hover:bg-slate-100/70 transition-colors text-left cursor-pointer text-xs font-bold text-theme-secondary"
                        contentClassName="p-3.5 border-t border-theme-subtle bg-white"
                    >
                        <div className="space-y-4">
                            <div className="flex items-center gap-3 p-4 bg-theme-accent/5 rounded-2xl border border-theme-accent/20">
                                <input
                                    type="checkbox"
                                    id="wallet-protectWithPassword"
                                    checked={protectWithPassword}
                                    onChange={(e) => setProtectWithPassword(e.target.checked)}
                                    className="h-5 w-5 rounded-lg border-theme-subtle text-theme-accent focus:ring-theme-accent transition-all"
                                />
                                <label htmlFor="wallet-protectWithPassword" className="text-sm font-bold text-theme-secondary">
                                    {t('voucher.export.protectWithPassword')}
                                </label>
                            </div>

                            {protectWithPassword && (
                                <div className="space-y-4 animate-in slide-in-from-top-2 duration-300">
                                    <div className="space-y-2">
                                        <label className="text-[10px] font-black text-theme-light uppercase tracking-widest px-1">{t('auth.password')}</label>
                                        <div className="relative">
                                            <input
                                                type={showExportPassword ? "text" : "password"}
                                                value={exportPassword}
                                                onChange={(e) => { setExportPassword(e.target.value); setExportError(""); }}
                                                placeholder={t('voucher.export.passwordPlaceholder')}
                                                className="w-full px-4 py-3 pr-20 border border-theme-subtle rounded-xl bg-bg-input text-theme-primary focus:outline-none focus:ring-2 focus:ring-theme-primary/20 focus:border-theme-primary shadow-inner-soft transition-all"
                                            />
                                            <button
                                                type="button"
                                                onClick={() => setShowExportPassword(!showExportPassword)}
                                                className="absolute right-3 top-1/2 -translate-y-1/2 text-xs font-bold text-theme-light hover:text-theme-primary transition-colors"
                                            >
                                                {showExportPassword ? t('voucher.export.hide') : t('voucher.export.show')}
                                            </button>
                                        </div>
                                    </div>
                                    <div className="space-y-2">
                                        <label className="text-[10px] font-black text-theme-light uppercase tracking-widest px-1">{t('auth.confirmPassword')}</label>
                                        <input
                                            type={showExportPassword ? "text" : "password"}
                                            value={exportPasswordConfirm}
                                            onChange={(e) => { setExportPasswordConfirm(e.target.value); setExportError(""); }}
                                            placeholder={t('voucher.export.confirmPasswordPlaceholder')}
                                            className="w-full px-4 py-3 border border-theme-subtle rounded-xl bg-bg-input text-theme-primary focus:outline-none focus:ring-2 focus:ring-theme-primary/20 focus:border-theme-primary shadow-inner-soft transition-all"
                                        />
                                    </div>
                                </div>
                            )}
                        </div>
                    </Disclosure>

                    {exportError && (
                        <div className="p-3 bg-rose-50 text-rose-600 rounded-xl text-xs font-bold border border-rose-100 animate-in shake duration-500">
                            {exportError}
                        </div>
                    )}
                </div>
                )
            }
            confirmText={isPostSuccess ? t('common.ok') : fileConfirmLabel}
            confirmVariant={isPostSuccess ? 'primary' : (isPostButtonActive ? 'secondary' : 'primary')}
            hideCancel={isPostSuccess}
            onConfirm={isPostSuccess ? resetAndClose : handleExportSigningRequest}
            onCancel={resetAndClose}
            isProcessing={isPostSuccess ? false : isExporting}
            confirmDisabled={
                isPostSuccess
                    ? false
                    : isResolvingCard || (encryptToDid && isSelectedAlreadySigned)
            }
        />
    );
}
