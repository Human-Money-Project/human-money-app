// src/components/wallet/OpenSignatureRequestsPanel.tsx
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { FileSignature, Inbox, Send, Trash2, ExternalLink, RefreshCw } from "lucide-react";
import { Card } from "../ui/Card";
import { Button } from "../ui/Button";
import { AlertBanner } from "../ui/AlertBanner";
import { formatSentAge } from "../voucher/SignatureRequestBanner";
import { useSession } from "../../context/SessionContext";
import { useNavigation } from "../../context/NavigationContext";
import { voucherService } from "../../services/voucherService";
import { postService } from "../../services/postService";
import { findContactByDid } from "../../utils/userIdHelper";
import { translateError } from "../../utils/errorHelper";
import type { Contact, FrontendPendingSignRequest, VoucherSummary } from "../../types";

export interface OpenSentSignRequestItem {
    voucherId: string;
    localInstanceId: string;
    recipientDid: string;
    sentAt: number;
    channel: "postbox" | "file";
    nominalAmount: string;
    displayCurrency: string;
    displayStandardName: string;
    isTestVoucher: boolean;
}

interface OpenSignatureRequestsPanelProps {
    receivedRequests: FrontendPendingSignRequest[];
    sentRequests: OpenSentSignRequestItem[];
    draftVouchers: VoucherSummary[];
    contacts: Contact[];
    onOpenVoucherDetails: (localInstanceId: string) => void;
    onChanged?: () => void;
}

function resolveDisplayName(
    contacts: Contact[],
    did: string,
    fallbackName?: string | null,
): string {
    const matched = findContactByDid(contacts, did);
    const contactName = [matched?.profile?.firstName, matched?.profile?.lastName]
        .filter((s): s is string => typeof s === "string" && s.trim().length > 0)
        .join(" ")
        .trim();
    if (contactName) return contactName;
    if (matched?.profile?.organization?.trim()) return matched.profile.organization.trim();
    if (fallbackName && fallbackName.trim()) return fallbackName.trim();
    return `…${did.slice(-6)}`;
}

export function OpenSignatureRequestsPanel({
    receivedRequests,
    sentRequests,
    draftVouchers,
    contacts,
    onOpenVoucherDetails,
    onChanged,
}: OpenSignatureRequestsPanelProps) {
    const { t } = useTranslation();
    const { protectAction } = useSession();
    const { navigate } = useNavigation();
    const [busyKey, setBusyKey] = useState<string | null>(null);
    const [errorMsg, setErrorMsg] = useState<string>("");

    if (
        receivedRequests.length === 0 &&
        sentRequests.length === 0 &&
        draftVouchers.length === 0
    ) {
        return null;
    }

    const handleOpenReceived = async (req: FrontendPendingSignRequest) => {
        setBusyKey(`open:${req.msgId}`);
        setErrorMsg("");
        try {
            const voucherData = await voucherService.openSigningRequest(req.containerBytes);
            if (voucherData) {
                navigate({
                    view: "sign_request",
                    voucherData,
                    requestMsgId: req.msgId,
                    senderDid: req.senderDid,
                    anchorManifestJson: voucherData.anchorManifestJson ?? undefined,
                    anchorDelegationsJson: voucherData.anchorDelegationsJson ?? undefined,
                });
            }
        } catch (e) {
            setErrorMsg(translateError(e, t));
        } finally {
            setBusyKey(null);
        }
    };

    const handleDismissReceived = async (msgId: string) => {
        setBusyKey(`dismiss:${msgId}`);
        setErrorMsg("");
        try {
            await protectAction(async (pwd) => {
                await postService.dismissPendingPostItem("sign_request", msgId, pwd || undefined);
            });
            onChanged?.();
        } catch (e) {
            setErrorMsg(translateError(e, t));
        } finally {
            setBusyKey(null);
        }
    };

    const handleDeleteSent = async (item: OpenSentSignRequestItem) => {
        const key = `del-sent:${item.voucherId}:${item.recipientDid}`;
        setBusyKey(key);
        setErrorMsg("");
        try {
            await protectAction(async (pwd) => {
                await postService.deleteSentSignRequest(
                    item.voucherId,
                    item.recipientDid,
                    pwd || undefined,
                );
            });
            onChanged?.();
        } catch (e) {
            setErrorMsg(translateError(e, t));
        } finally {
            setBusyKey(null);
        }
    };

    return (
        <Card
            data-testid="open-signature-requests-panel"
            className="p-4 sm:p-5 space-y-4 border border-theme-subtle/70"
        >
            <div className="flex items-center gap-2">
                <FileSignature size={16} className="text-theme-primary" />
                <h3 className="text-xs font-black uppercase tracking-widest text-theme-primary">
                    {t("wallet.endorsements.openRequestsTitle")}
                </h3>
            </div>

            {errorMsg && (
                <AlertBanner variant="error" onDismiss={() => setErrorMsg("")}>
                    {errorMsg}
                </AlertBanner>
            )}

            {receivedRequests.length > 0 && (
                <div className="space-y-2" data-testid="open-received-sign-requests">
                    <p className="text-[11px] font-bold text-theme-secondary flex items-center gap-1.5">
                        <Inbox size={13} className="text-teal-600" />
                        <span>
                            {t("wallet.endorsements.receivedRequestsHeading", {
                                count: receivedRequests.length,
                            })}
                        </span>
                    </p>
                    <div className="space-y-2">
                        {receivedRequests.map((req) => {
                            const name = resolveDisplayName(contacts, req.senderDid, req.senderName);
                            const isBusy =
                                busyKey === `open:${req.msgId}` || busyKey === `dismiss:${req.msgId}`;
                            return (
                                <div
                                    key={req.msgId}
                                    data-testid={`received-sign-request-${req.msgId}`}
                                    className="flex flex-wrap items-center justify-between gap-2.5 p-3 rounded-xl bg-teal-50/50 border border-teal-200/70"
                                >
                                    <div className="min-w-0">
                                        <p className="text-xs font-bold text-theme-primary break-words">
                                            {name}
                                        </p>
                                        <p className="text-[11px] text-theme-light">
                                            {formatSentAge(req.createdAt, t)}
                                        </p>
                                    </div>
                                    <div className="flex items-center gap-2 shrink-0">
                                        <Button
                                            type="button"
                                            size="xs"
                                            variant="outline"
                                            disabled={isBusy}
                                            data-testid={`dismiss-received-sign-request-${req.msgId}`}
                                            onClick={() => void handleDismissReceived(req.msgId)}
                                            className="gap-1 text-theme-light hover:text-rose-600"
                                        >
                                            <Trash2 size={12} />
                                            <span>{t("common.delete")}</span>
                                        </Button>
                                        <Button
                                            type="button"
                                            size="xs"
                                            variant="primary"
                                            disabled={isBusy}
                                            data-testid={`open-received-sign-request-${req.msgId}`}
                                            onClick={() => void handleOpenReceived(req)}
                                            className="gap-1 bg-teal-600 hover:bg-teal-700 text-white"
                                        >
                                            {busyKey === `open:${req.msgId}` ? (
                                                <RefreshCw size={12} className="animate-spin" />
                                            ) : (
                                                <FileSignature size={12} />
                                            )}
                                            <span>{t("dashboard.checkAndSign")}</span>
                                        </Button>
                                    </div>
                                </div>
                            );
                        })}
                    </div>
                </div>
            )}

            {sentRequests.length > 0 && (
                <div className="space-y-2" data-testid="open-sent-sign-requests">
                    <p className="text-[11px] font-bold text-theme-secondary flex items-center gap-1.5">
                        <Send size={13} className="text-amber-600" />
                        <span>
                            {t("wallet.endorsements.sentRequestsHeading", {
                                count: sentRequests.length,
                            })}
                        </span>
                    </p>
                    <div className="space-y-2">
                        {sentRequests.map((item) => {
                            const name = resolveDisplayName(contacts, item.recipientDid);
                            const rowKey = `${item.voucherId}:${item.recipientDid}`;
                            const isBusy = busyKey === `del-sent:${rowKey}`;
                            const channelLabel =
                                item.channel === "postbox"
                                    ? t("voucher.signRequest.channelPostbox", "Postfach")
                                    : t("voucher.signRequest.channelFile", "Datei");
                            return (
                                <div
                                    key={rowKey}
                                    data-testid={`sent-sign-request-${item.voucherId}-${item.recipientDid}`}
                                    className="flex flex-wrap items-center justify-between gap-2.5 p-3 rounded-xl bg-amber-50/50 border border-amber-200/70"
                                >
                                    <div className="min-w-0">
                                        <p className="text-xs font-bold text-theme-primary break-words">
                                            {name} · {item.nominalAmount} {item.displayCurrency}
                                        </p>
                                        <p className="text-[11px] text-theme-light">
                                            {item.displayStandardName} · {channelLabel} ·{" "}
                                            {formatSentAge(item.sentAt, t)}
                                        </p>
                                    </div>
                                    <div className="flex items-center gap-2 shrink-0">
                                        <Button
                                            type="button"
                                            size="xs"
                                            variant="outline"
                                            disabled={isBusy}
                                            data-testid={`delete-sent-sign-request-${item.voucherId}-${item.recipientDid}`}
                                            onClick={() => void handleDeleteSent(item)}
                                            className="gap-1 text-theme-light hover:text-rose-600"
                                        >
                                            <Trash2 size={12} />
                                            <span>{t("common.delete")}</span>
                                        </Button>
                                        <Button
                                            type="button"
                                            size="xs"
                                            variant="outline"
                                            data-testid={`open-sent-sign-voucher-${item.localInstanceId}`}
                                            onClick={() => onOpenVoucherDetails(item.localInstanceId)}
                                            className="gap-1"
                                        >
                                            <span>{t("wallet.endorsements.openDetails")}</span>
                                            <ExternalLink size={12} />
                                        </Button>
                                    </div>
                                </div>
                            );
                        })}
                    </div>
                </div>
            )}

            {draftVouchers.length > 0 && (
                <div className="space-y-2" data-testid="open-draft-vouchers">
                    <p className="text-[11px] font-bold text-theme-secondary flex items-center gap-1.5">
                        <FileSignature size={13} className="text-theme-primary" />
                        <span>
                            {t("wallet.endorsements.draftVouchersHeading", {
                                count: draftVouchers.length,
                            })}
                        </span>
                    </p>
                    <div className="space-y-2">
                        {draftVouchers.map((draft) => (
                            <div
                                key={draft.localInstanceId}
                                data-testid={`open-draft-voucher-${draft.localInstanceId}`}
                                className="flex flex-wrap items-center justify-between gap-2.5 p-3 rounded-xl bg-slate-50/70 border border-theme-subtle/70"
                            >
                                <div className="min-w-0">
                                    <p className="text-xs font-bold text-theme-primary break-words">
                                        {draft.currentAmount} {draft.displayCurrency} ·{" "}
                                        {draft.displayStandardName}
                                    </p>
                                    <p className="text-[11px] text-theme-light">
                                        {t("voucher.needsMoreSignatures")}
                                    </p>
                                </div>
                                <Button
                                    type="button"
                                    size="xs"
                                    variant="primary"
                                    data-testid={`open-draft-btn-${draft.localInstanceId}`}
                                    onClick={() => onOpenVoucherDetails(draft.localInstanceId)}
                                    className="gap-1 shrink-0"
                                >
                                    <span>{t("voucher.requestSignaturesBtn")}</span>
                                    <ExternalLink size={12} />
                                </Button>
                            </div>
                        ))}
                    </div>
                </div>
            )}
        </Card>
    );
}
