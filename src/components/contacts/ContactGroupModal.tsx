// src/components/contacts/ContactGroupModal.tsx
import React, { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link2, ShieldCheck, Users } from 'lucide-react';
import type { Contact } from '../../types';
import {
    formatGroupedContactName,
    getBaseContactName,
    getContactGroupMembers,
    getGroupDisplayName,
    shortDidSuffix,
} from '../../utils/contactGrouping';
import { AlertBanner } from '../ui/AlertBanner';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { ModalShell } from '../ui/ModalShell';
import { translateError } from '../../utils/errorHelper';

export interface ContactGroupModalProps {
    isOpen: boolean;
    sourceContact: Contact | null;
    allContacts: readonly Contact[];
    onClose: () => void;
    onConfirm: (params: {
        sourceDid: string;
        targetDid: string;
        groupName: string;
        sourceLabel?: string;
        targetLabel?: string;
        copyTrustFromTarget: boolean;
    }) => Promise<void>;
}

interface TargetOption {
    representative: Contact;
    displayLabel: string;
    groupId: string | null;
    groupSize: number;
    groupName: string;
}

export const ContactGroupModal: React.FC<ContactGroupModalProps> = ({
    isOpen,
    sourceContact,
    allContacts,
    onClose,
    onConfirm,
}) => {
    const { t } = useTranslation();
    const [step, setStep] = useState<'pick' | 'trust'>('pick');
    const [selectedTargetDid, setSelectedTargetDid] = useState('');
    const [groupName, setGroupName] = useState('');
    const [sourceLabel, setSourceLabel] = useState('');
    const [targetLabel, setTargetLabel] = useState('');
    const [isSaving, setIsSaving] = useState(false);
    const [errorMsg, setErrorMsg] = useState<string | null>(null);

    const sourceGroupMembers = useMemo(
        () =>
            sourceContact?.groupId
                ? getContactGroupMembers(allContacts, sourceContact.groupId)
                : [],
        [allContacts, sourceContact],
    );
    const sourceIsGrouped = sourceGroupMembers.length >= 2;

    const targetOptions = useMemo<TargetOption[]>(() => {
        if (!sourceContact) return [];
        const seenGroups = new Set<string>();
        const opts: TargetOption[] = [];
        for (const c of allContacts) {
            if (c.did === sourceContact.did) continue;
            if (sourceIsGrouped && c.groupId && c.groupId === sourceContact.groupId) continue;
            const gid = c.groupId?.trim() || null;
            if (gid) {
                const members = getContactGroupMembers(allContacts, gid);
                if (members.length >= 2) {
                    if (seenGroups.has(gid)) continue;
                    seenGroups.add(gid);
                    const gName = getGroupDisplayName(members);
                    opts.push({
                        representative: members[0],
                        displayLabel: `${gName} (${t('contacts.groupAccountCount', { count: members.length, defaultValue: `${members.length} Konten` })})`,
                        groupId: gid,
                        groupSize: members.length,
                        groupName: gName,
                    });
                    continue;
                }
            }
            const name = getBaseContactName(c) || c.accountLabel?.trim() || shortDidSuffix(c.did);
            opts.push({
                representative: c,
                displayLabel: name,
                groupId: null,
                groupSize: 1,
                groupName: name,
            });
        }
        return opts.sort((a, b) => a.displayLabel.toLowerCase().localeCompare(b.displayLabel.toLowerCase()));
    }, [allContacts, sourceContact, sourceIsGrouped, t]);

    const selectedTarget = useMemo(
        () => targetOptions.find((o) => o.representative.did === selectedTargetDid) || null,
        [targetOptions, selectedTargetDid],
    );

    const isMergingTwoGroups = Boolean(sourceIsGrouped && selectedTarget && selectedTarget.groupSize >= 2);
    const mergedCount =
        (sourceIsGrouped ? sourceGroupMembers.length : 1) +
        (selectedTarget ? selectedTarget.groupSize : 0);

    const canOfferTrustCopy = useMemo(() => {
        if (!sourceContact || !selectedTarget) return false;
        if (isMergingTwoGroups || sourceIsGrouped) return false;
        const srcTrust = sourceContact.trustLevel ?? 0;
        const tgtTrust = selectedTarget.representative.trustLevel ?? 0;
        return srcTrust === 0 && tgtTrust >= 1 && tgtTrust <= 3;
    }, [sourceContact, selectedTarget, isMergingTwoGroups, sourceIsGrouped]);

    useEffect(() => {
        if (!isOpen || !sourceContact) return;
        setStep('pick');
        setSourceLabel(sourceContact.accountLabel || '');
        const first = targetOptions[0] ?? null;
        setSelectedTargetDid(first?.representative.did || '');
        const defaultName =
            sourceIsGrouped && (!first || first.groupSize < 2)
                ? getGroupDisplayName(sourceGroupMembers)
                : first?.groupName || '';
        setGroupName(defaultName);
        setTargetLabel(first?.representative.accountLabel || '');
        setErrorMsg(null);
        setIsSaving(false);
    }, [isOpen, sourceContact]); // eslint-disable-line react-hooks/exhaustive-deps

    const handleTargetChange = (did: string) => {
        setSelectedTargetDid(did);
        setErrorMsg(null);
        const match = targetOptions.find((o) => o.representative.did === did);
        if (match) {
            const defaultName =
                sourceIsGrouped && match.groupSize < 2
                    ? getGroupDisplayName(sourceGroupMembers)
                    : match.groupName;
            setGroupName(defaultName);
            setTargetLabel(match.representative.accountLabel || '');
        }
    };

    const submit = async (copyTrustFromTarget: boolean) => {
        if (!sourceContact || !selectedTarget || isSaving) return;
        setIsSaving(true);
        setErrorMsg(null);
        try {
            await onConfirm({
                sourceDid: sourceContact.did,
                targetDid: selectedTarget.representative.did,
                groupName: groupName.trim(),
                sourceLabel: sourceLabel.trim(),
                targetLabel: selectedTarget.groupSize < 2 ? targetLabel.trim() : undefined,
                copyTrustFromTarget,
            });
            onClose();
        } catch (err) {
            setErrorMsg(translateError(err, t));
        } finally {
            setIsSaving(false);
        }
    };

    if (!isOpen || !sourceContact) return null;

    const sourceDisplay = formatGroupedContactName(sourceContact, allContacts);
    const targetTrustLevel = selectedTarget?.representative.trustLevel ?? 0;

    return (
        <ModalShell
            isOpen={isOpen}
            onClose={onClose}
            maxWidth="md"
            title={
                <div className="flex items-center gap-2 text-theme-primary">
                    {step === 'trust' ? <ShieldCheck size={18} /> : <Link2 size={18} />}
                    <span>
                        {step === 'trust'
                            ? t('contacts.groupTrustPromptTitle', 'Vertrauensstufe übernehmen?')
                            : t('contacts.groupModalTitle', 'Mit Kontakt gruppieren')}
                    </span>
                </div>
            }
            footer={
                step === 'trust' ? (
                    <div className="flex flex-wrap items-center justify-end gap-2 w-full">
                        <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            disabled={isSaving}
                            data-testid="group-trust-keep-separate"
                            onClick={() => void submit(false)}
                        >
                            {t('contacts.groupTrustKeepBtn', 'Getrennt lassen')}
                        </Button>
                        <Button
                            type="button"
                            size="sm"
                            disabled={isSaving}
                            data-testid="group-trust-copy-btn"
                            onClick={() => void submit(true)}
                        >
                            {t('contacts.groupTrustCopyBtn', {
                                level: targetTrustLevel,
                                defaultValue: `Stufe ${targetTrustLevel} übernehmen`,
                            })}
                        </Button>
                    </div>
                ) : (
                    <div className="flex flex-wrap items-center justify-end gap-2 w-full">
                        <Button type="button" variant="outline" size="sm" onClick={onClose} disabled={isSaving}>
                            {t('common.cancel', 'Abbrechen')}
                        </Button>
                        <Button
                            type="button"
                            size="sm"
                            disabled={!selectedTarget || isSaving}
                            data-testid="group-modal-continue"
                            onClick={() => {
                                if (canOfferTrustCopy) {
                                    setStep('trust');
                                } else {
                                    void submit(false);
                                }
                            }}
                        >
                            {canOfferTrustCopy
                                ? t('common.next', 'Weiter')
                                : isMergingTwoGroups
                                  ? t('contacts.groupMergeConfirmBtn', {
                                        count: mergedCount,
                                        defaultValue: `Alle ${mergedCount} zusammenführen`,
                                    })
                                  : t('contacts.groupConfirmBtn', 'Gruppieren')}
                        </Button>
                    </div>
                )
            }
        >
            {step === 'trust' ? (
                <div className="space-y-4 text-sm text-theme-secondary">
                    {errorMsg && (
                        <AlertBanner variant="error" data-testid="group-modal-error">
                            {errorMsg}
                        </AlertBanner>
                    )}
                    <p>
                        {t('contacts.groupTrustPromptDesc', {
                            source: sourceDisplay,
                            target: selectedTarget?.groupName || '',
                            level: targetTrustLevel,
                            defaultValue: `„${selectedTarget?.groupName || ''}“ hat aktuell Vertrauensstufe ${targetTrustLevel}. Soll „${sourceDisplay}“ ebenfalls Stufe ${targetTrustLevel} erhalten?`,
                        })}
                    </p>
                    <p className="text-xs text-theme-light">
                        {t(
                            'contacts.groupTrustPromptHint',
                            'Beide Konten bleiben technisch getrennt — du kannst die Stufe später jederzeit einzeln ändern.',
                        )}
                    </p>
                </div>
            ) : targetOptions.length === 0 ? (
                <p className="text-sm text-theme-light">
                    {t('contacts.groupNoTargets', 'Es gibt noch keinen anderen Kontakt zum Gruppieren.')}
                </p>
            ) : (
                <div className="space-y-4">
                    {errorMsg && (
                        <AlertBanner variant="error" data-testid="group-modal-error">
                            {errorMsg}
                        </AlertBanner>
                    )}
                    <p className="text-xs text-theme-light">
                        {t(
                            'contacts.groupLocalOnlyHint',
                            'Nur auf diesem Gerät: Beide Schlüssel bleiben für Zahlungen, Sperren und den Netzwerk-Atlas technisch vollständig getrennt.',
                        )}
                    </p>

                    <div>
                        <label
                            htmlFor="group-target-select"
                            className="block text-xs font-bold text-theme-light uppercase tracking-wider mb-1.5"
                        >
                            {t('contacts.groupTargetLabel', 'Zielperson')}
                        </label>
                        <select
                            id="group-target-select"
                            data-testid="group-target-select"
                            value={selectedTargetDid}
                            onChange={(e) => handleTargetChange(e.target.value)}
                            className="w-full bg-white border border-theme-subtle rounded-xl px-3.5 py-2.5 text-sm text-theme-secondary focus:outline-none focus:ring-2 focus:ring-theme-primary/20"
                        >
                            {targetOptions.map((opt) => (
                                <option key={opt.representative.did} value={opt.representative.did}>
                                    {opt.displayLabel}
                                </option>
                            ))}
                        </select>
                    </div>

                    <div>
                        <label
                            htmlFor="group-name-input"
                            className="block text-xs font-bold text-theme-light uppercase tracking-wider mb-1.5"
                        >
                            {t('contacts.groupNameLabel', 'Gemeinsamer Anzeigename')}
                        </label>
                        <Input
                            id="group-name-input"
                            data-testid="group-name-input"
                            value={groupName}
                            onChange={(e) => setGroupName(e.target.value)}
                            placeholder={selectedTarget?.groupName || ''}
                        />
                    </div>

                    <div>
                        <label
                            htmlFor="group-source-label-input"
                            className="block text-xs font-bold text-theme-light uppercase tracking-wider mb-1.5"
                        >
                            {t('contacts.accountLabelFor', {
                                name: sourceDisplay,
                                defaultValue: `Etikett für „${sourceDisplay}“ (optional)`,
                            })}
                        </label>
                        <Input
                            id="group-source-label-input"
                            data-testid="group-source-label-input"
                            value={sourceLabel}
                            onChange={(e) => setSourceLabel(e.target.value)}
                            placeholder={t('contacts.accountLabelPlaceholder', 'z. B. Handy, Tresor, Laden')}
                        />
                    </div>

                    {selectedTarget && selectedTarget.groupSize < 2 && (
                        <div>
                            <label
                                htmlFor="group-target-label-input"
                                className="block text-xs font-bold text-theme-light uppercase tracking-wider mb-1.5"
                            >
                                {t('contacts.accountLabelFor', {
                                    name: selectedTarget.groupName,
                                    defaultValue: `Etikett für „${selectedTarget.groupName}“ (optional)`,
                                })}
                            </label>
                            <Input
                                id="group-target-label-input"
                                data-testid="group-target-label-input"
                                value={targetLabel}
                                onChange={(e) => setTargetLabel(e.target.value)}
                                placeholder={t('contacts.accountLabelPlaceholder', 'z. B. Handy, Tresor, Laden')}
                            />
                        </div>
                    )}

                    {isMergingTwoGroups && (
                        <AlertBanner variant="info" data-testid="group-merge-warning">
                            <div className="flex items-start gap-2">
                                <Users size={15} className="shrink-0 mt-0.5" />
                                <span>
                                    {t('contacts.groupMergeWarning', {
                                        count: mergedCount,
                                        name: groupName.trim() || selectedTarget?.groupName || '',
                                        defaultValue: `Alle ${mergedCount} Konten werden unter „${groupName.trim() || selectedTarget?.groupName || ''}“ zusammengeführt. Bestehende Vertrauensstufen bleiben einzeln erhalten.`,
                                    })}
                                </span>
                            </div>
                        </AlertBanner>
                    )}
                </div>
            )}
        </ModalShell>
    );
};
