// src/components/EmergencyKitModal.tsx
import React, { useState, useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { ModalShell } from '../ui/ModalShell';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { AlertBanner } from '../ui/AlertBanner';
import { QrCodeDisplay, sanitizeQrSvg } from '../ui/QrCodeDisplay';
import { recoveryService } from '../../services/recoveryService';
import { EmergencyControlWordCheck, ExportedMnemonicKitDto } from '../../types';
import { stringifyError, translateError } from '../../utils/errorHelper';
import { saveBytesToFile } from '../../utils/fileIo';
import { isAndroidPlatform } from '../../utils/platform';
import { pickControlWordIndices, splitSeedColumns } from '../../utils/seedUtils';
import { useSensitiveScreenGuard } from '../../hooks/useSensitiveScreenGuard';
import { logger } from '../../utils/log';
import {
    FileText,
    Printer,
    Download,
    CheckCircle2,
    KeyRound,
    ArrowRight,
    Info,
} from 'lucide-react';

interface EmergencyKitModalProps {
    isOpen: boolean;
    onClose: () => void;
    onSuccess?: () => void;
}

type ModalStep = 'unlock' | 'view_sheet' | 'confirm_word' | 'success';

function formatPassphraseWordOrdinal(wordCount: number, lang: string): string {
    const next = wordCount === 12 ? 13 : 25;
    const base = (lang || 'en').split('-')[0].toLowerCase();
    if (base === 'de') return `${next}.`;
    if (base === 'es') return `${next}.º`;
    if (base === 'fr') return `${next}e`;
    if (base === 'it') return `${next}ª`;
    return next === 13 ? '13th' : '25th';
}

export const EmergencyKitModal: React.FC<EmergencyKitModalProps> = ({
    isOpen,
    onClose,
    onSuccess,
}) => {
    const { t, i18n } = useTranslation();
    useSensitiveScreenGuard(isOpen);
    const isAndroid = isAndroidPlatform();
    const [step, setStep] = useState<ModalStep>('unlock');
    const [password, setPassword] = useState<string>('');
    const [kitData, setKitData] = useState<ExportedMnemonicKitDto | null>(null);
    const [isNotRetained, setIsNotRetained] = useState<boolean>(false);

    // Confirmation step state (3 stratified control words, 1-based indices)
    const [controlWordIndices, setControlWordIndices] = useState<number[]>([]);
    const [controlWordInputs, setControlWordInputs] = useState<Record<number, string>>({});

    const [isLoading, setIsLoading] = useState<boolean>(false);
    const [isSavingHtml, setIsSavingHtml] = useState<boolean>(false);
    const [errorMsg, setErrorMsg] = useState<string>('');
    const openGenRef = useRef<number>(0);

    useEffect(() => {
        openGenRef.current += 1;
        if (!isOpen) {
            setStep('unlock');
            setPassword('');
            setKitData(null);
            setIsNotRetained(false);
            setControlWordIndices([]);
            setControlWordInputs({});
            setErrorMsg('');
            setIsLoading(false);
            setIsSavingHtml(false);
            return;
        }

        setStep('unlock');
        setPassword('');
        setKitData(null);
        setIsNotRetained(false);
        setControlWordIndices([]);
        setControlWordInputs({});
        setErrorMsg('');
        setIsLoading(false);
        setIsSavingHtml(false);
    }, [isOpen]);

    const handleUnlock = async (e: React.FormEvent) => {
        e.preventDefault();
        if (!password || isLoading) return;

        setIsLoading(true);
        setErrorMsg('');

        try {
            const dto = await recoveryService.exportProfileMnemonic(password);
            if (!dto) {
                setIsNotRetained(true);
            } else {
                setKitData(dto);
                const phraseWords = dto.phrase.trim().split(/\s+/).filter(Boolean);
                const indices = pickControlWordIndices(phraseWords.length).map((i) => i + 1);
                setControlWordIndices(indices);
                setControlWordInputs({});
                setStep('view_sheet');
            }
        } catch (err) {
            setErrorMsg(translateError(err, t));
        } finally {
            setIsLoading(false);
        }
    };

    const handlePrint = () => {
        window.print();
    };

    const escapeHtml = (val: string): string =>
        val
            .replace(/&/g, '&amp;')
            .replace(/</g, '&lt;')
            .replace(/>/g, '&gt;')
            .replace(/"/g, '&quot;');

    const handleDownloadHtml = async () => {
        if (!kitData || isSavingHtml) return;
        const words = kitData.phrase.trim().split(/\s+/).filter(Boolean);
        const wordNumber = formatPassphraseWordOrdinal(words.length, i18n.language);
        const { left, right } = splitSeedColumns(words);
        const renderColumnHtml = (entries: Array<{ item: string; index: number }>, start: number, end: number) =>
            `<div class="words-col"><div class="col-header">${start} – ${end} ↓</div>${entries
                .map(
                    ({ item, index }) =>
                        `<div class="word-row"><span class="word-num">${index + 1}</span><span class="word-val">${escapeHtml(item)}</span></div>`
                )
                .join('')}</div>`;
        const wordsHtml = `${renderColumnHtml(left, 1, left.length)}${renderColumnHtml(right, left.length + 1, words.length)}`;

        const syncsHtml =
            kitData.syncUrls && kitData.syncUrls.length > 0
                ? kitData.syncUrls.map((s) => `<li>${escapeHtml(s)}</li>`).join('')
                : `<li>${escapeHtml(t('backup.emergencyKitNoSyncs'))}</li>`;

        const guardiansHtml =
            kitData.guardianNames && kitData.guardianNames.length > 0
                ? kitData.guardianNames.map((g) => `<li>${escapeHtml(g)}</li>`).join('')
                : `<li>${escapeHtml(t('backup.emergencyKitNoGuardians'))}</li>`;

        const passphraseNote = kitData.hasBip39Passphrase
            ? `<div class="warn"><b>${escapeHtml(t('backup.emergencyKitPassphraseActiveTitle', { wordNumber }))}</b> ${escapeHtml(t('backup.emergencyKitPassphraseActiveNote', { wordNumber }))}</div>`
            : `<p style="font-size:13px;color:#444;">${escapeHtml(t('backup.emergencyKitPassphraseNoneNote', { wordNumber }))}</p>`;

        const safeQrSvg = sanitizeQrSvg(kitData.qrSvg);
        const qrHtml = safeQrSvg
            ? `<div class="section"><h3>${escapeHtml(t('backup.emergencyKitQrHeading'))}</h3><div style="width:200px;height:200px;padding:8px;border:1px solid #ccc;border-radius:8px;background:#fff;">${safeQrSvg}</div></div>`
            : '';

        const htmlLang = escapeHtml((i18n.language || 'en').split('-')[0] || 'en');
        const fullHtml = `<!DOCTYPE html>
<html lang="${htmlLang}">
<head>
<meta charset="utf-8">
<title>${escapeHtml(t('backup.emergencyKitDocTitle'))}</title>
<style>
body { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; margin: 40px; color: #111; line-height: 1.5; }
.alert { background: #fee2e2; border: 2px solid #ef4444; color: #991b1b; padding: 16px; border-radius: 8px; font-weight: bold; text-align: center; margin-bottom: 24px; }
.warn { background: #fef3c7; border: 1px solid #f59e0b; color: #92400e; padding: 12px; border-radius: 8px; margin-bottom: 16px; font-size: 13px; }
.section { margin-bottom: 24px; }
.words-columns { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; margin: 16px 0; }
.words-col { border: 1px solid #cbd5e1; border-radius: 8px; overflow: hidden; }
.col-header { background: #f1f5f9; padding: 6px 10px; font-size: 11px; font-weight: 700; color: #475569; border-bottom: 1px solid #cbd5e1; }
.word-row { display: flex; align-items: center; gap: 10px; padding: 6px 10px; border-bottom: 1px solid #e2e8f0; font-family: monospace; font-size: 13px; }
.word-row:last-child { border-bottom: none; }
.word-num { display: inline-block; width: 24px; text-align: center; background: #e2e8f0; border-radius: 4px; font-size: 11px; font-weight: 700; color: #334155; padding: 1px 0; }
.word-val { font-weight: 700; color: #0f172a; }
.footer { font-size: 12px; color: #666; margin-top: 40px; border-top: 1px solid #eee; padding-top: 10px; word-break: break-all; }
</style>
</head>
<body>
<div class="alert">
  ${escapeHtml(t('backup.emergencyKitRedAlert'))}
</div>
<h2>${escapeHtml(t('backup.emergencyKitHtmlHeading'))}</h2>
${passphraseNote}
<div class="section">
  <h3>${escapeHtml(t('backup.emergencyKitManualWordsTitle', { count: words.length }))}</h3>
  <div class="words-columns">${wordsHtml}</div>
</div>
${qrHtml}
<div class="section">
  <h3>${escapeHtml(t('backup.emergencyKitSyncUrls'))}</h3>
  <ul>${syncsHtml}</ul>
</div>
<div class="section">
  <h3>${escapeHtml(t('backup.emergencyKitGuardianNames'))}</h3>
  <ul>${guardiansHtml}</ul>
</div>
<div class="section">
  <h3>${escapeHtml(t('backup.emergencyKitInstructionsHeading'))}</h3>
  <ol>
    <li>${escapeHtml(t('backup.emergencyKitInstructions1').replace(/^\d+\.\s*/, ''))}</li>
    <li>${escapeHtml(t('backup.emergencyKitInstructions2').replace(/^\d+\.\s*/, ''))}</li>
    <li>${escapeHtml(t('backup.emergencyKitInstructions3').replace(/^\d+\.\s*/, ''))}</li>
  </ol>
</div>
<div class="footer">${escapeHtml(t('backup.emergencyKitFooterPrefix'))} &bull; URI: <code>${escapeHtml(kitData.kitUri)}</code> </div>
</body>
</html>`;

        const saveGen = openGenRef.current;
        setIsSavingHtml(true);
        setErrorMsg('');
        try {
            await saveBytesToFile(new TextEncoder().encode(fullHtml), {
                defaultFilename: `humoco-emergency-kit-${Date.now()}.html`,
                filters: [{ name: 'HTML', extensions: ['html'] }],
                mimeType: 'text/html;charset=utf-8',
            });
        } catch (err) {
            if (openGenRef.current !== saveGen) return;
            logger.error(`Emergency kit HTML export failed: ${stringifyError(err)}`);
            setErrorMsg(translateError(err, t));
        } finally {
            if (openGenRef.current === saveGen) {
                setIsSavingHtml(false);
            }
        }
    };

    const handleConfirmWord = async (e: React.FormEvent) => {
        e.preventDefault();
        const allFilled =
            controlWordIndices.length === 3 &&
            controlWordIndices.every((idx) => (controlWordInputs[idx] || '').trim().length > 0);
        if (!allFilled || isLoading) return;

        setIsLoading(true);
        setErrorMsg('');

        try {
            const checks: EmergencyControlWordCheck[] = controlWordIndices.map((wordIndex) => ({
                wordIndex,
                word: (controlWordInputs[wordIndex] || '').trim(),
            }));
            await recoveryService.confirmEmergencySheetSaved(password, checks);
            setPassword('');
            setKitData(null);
            setControlWordIndices([]);
            setControlWordInputs({});
            setStep('success');
            onSuccess?.();
        } catch (err) {
            setErrorMsg(translateError(err, t));
        } finally {
            setIsLoading(false);
        }
    };

    if (!isOpen) return null;

    const words = kitData?.phrase ? kitData.phrase.trim().split(/\s+/).filter(Boolean) : [];
    const { left: leftWords, right: rightWords } = splitSeedColumns(words);
    const allControlWordsFilled =
        controlWordIndices.length === 3 &&
        controlWordIndices.every((idx) => (controlWordInputs[idx] || '').trim().length > 0);

    return (
        <ModalShell
            isOpen={isOpen}
            onClose={onClose}
            maxWidth="xl"
            title={t('backup.emergencyKitTitle')}
        >
            <div className="space-y-6 min-w-0">
                {errorMsg && (
                    <AlertBanner
                        variant="error"
                        onDismiss={() => setErrorMsg('')}
                    >
                        {errorMsg}
                    </AlertBanner>
                )}

                {/* Case 0: Mnemonic was not retained */}
                {isNotRetained && (
                    <div className="space-y-4 animate-in fade-in duration-300">
                        <div className="p-4 bg-amber-500/10 border border-amber-500/20 rounded-2xl flex items-start gap-3">
                            <Info className="text-amber-500 shrink-0 mt-0.5" size={20} />
                            <p className="text-xs text-theme-secondary font-medium leading-relaxed">
                                {t('backup.emergencyKitNotRetainedHint')}
                            </p>
                        </div>
                        <div className="flex justify-end">
                            <Button type="button" variant="primary" onClick={onClose}>
                                {t('common.close')}
                            </Button>
                        </div>
                    </div>
                )}

                {/* Step 1: Unlock with Password */}
                {!isNotRetained && step === 'unlock' && (
                    <form onSubmit={handleUnlock} className="space-y-4 animate-in fade-in duration-300">
                        <p className="text-xs text-theme-light">
                            {isAndroid ? t('backup.emergencyKitDescAndroid') : t('backup.emergencyKitDesc')}
                        </p>

                        <div className="space-y-1.5">
                            <label className="text-xs font-bold text-theme-secondary uppercase tracking-wider flex items-center gap-1.5">
                                <KeyRound size={15} className="text-theme-primary" />
                                {t('profile.accessPassword')}
                            </label>
                            <Input
                                type="password"
                                showToggle
                                value={password}
                                onChange={(e) => setPassword(e.target.value)}
                                placeholder={t('auth.enterAccessPassword')}
                                className="text-xs"
                            />
                        </div>

                        <div className="flex justify-end gap-3 pt-2">
                            <Button type="button" variant="outline" onClick={onClose} disabled={isLoading}>
                                {t('common.cancel')}
                            </Button>
                            <Button
                                type="submit"
                                variant="primary"
                                disabled={!password || isLoading}
                                data-testid="unlock-emergency-kit-btn"
                                className="flex items-center gap-2"
                            >
                                <FileText size={16} />
                                {isLoading ? t('common.loading') : t('common.confirm')}
                            </Button>
                        </div>
                    </form>
                )}

                {/* Step 2: View Printable Sheet */}
                {!isNotRetained && step === 'view_sheet' && kitData && (
                    <div className="space-y-6 min-w-0 animate-in fade-in duration-300">
                        {/* Top action row */}
                        <div className="flex flex-wrap gap-2 justify-end min-w-0">
                            {!isAndroid && (
                                <Button
                                    type="button"
                                    variant="secondary"
                                    size="sm"
                                    onClick={handlePrint}
                                    className="flex items-center gap-2 text-xs"
                                >
                                    <Printer size={15} />
                                    {t('backup.emergencyKitPrintButton')}
                                </Button>
                            )}
                            <Button
                                type="button"
                                variant="secondary"
                                size="sm"
                                onClick={handleDownloadHtml}
                                disabled={isSavingHtml}
                                className="flex items-center gap-2 text-xs"
                            >
                                <Download size={15} />
                                {t('backup.emergencyKitDownloadHtmlButton')}
                            </Button>
                        </div>

                        {/* Main sheet preview */}
                        <div
                            id="emergency-sheet-printable"
                            className="p-4 sm:p-5 bg-white text-slate-900 rounded-2xl border border-slate-200 shadow-sm space-y-5"
                        >
                            {/* Red warning alert */}
                            <div className="p-3.5 bg-rose-600 text-white rounded-xl font-black text-xs text-center tracking-wide uppercase shadow-sm">
                                {t('backup.emergencyKitRedAlert')}
                            </div>

                            {/* QR and Title */}
                            <div className="flex flex-col sm:flex-row items-center gap-4 justify-between border-b border-slate-100 pb-4">
                                <div>
                                    <h3 className="font-black text-sm uppercase tracking-wider text-slate-900">
                                        {t('backup.emergencyKitDocTitle')}
                                    </h3>
                                    <p className="text-xs text-slate-500 mt-0.5">
                                        {t('backup.emergencyKitScanQr')}
                                    </p>
                                </div>
                                {kitData.qrSvg ? (
                                    <QrCodeDisplay
                                        svg={kitData.qrSvg}
                                        value={kitData.kitUri}
                                        size={200}
                                        includeMargin={true}
                                        ariaLabel={t('backup.emergencyKitQrHeading')}
                                        className="shrink-0"
                                    />
                                ) : (
                                    <p
                                        data-testid="emergency-kit-qr-omitted"
                                        className="text-xs text-slate-600 max-w-xs bg-slate-50 border border-slate-200 rounded-xl px-3 py-2"
                                    >
                                        {t('backup.emergencyKitQrOmitted', 'QR code omitted because multiple sync URLs exceed scannable print density — all sync addresses and your recovery words are printed below.')}
                                    </p>
                                )}
                            </div>

                            {/* 12 or 24 Cleartext Words */}
                            <div className="space-y-2">
                                <span className="text-[11px] font-bold uppercase tracking-wider text-slate-600 block">
                                    {t('backup.emergencyKitManualWordsTitle', { count: words.length })}
                                </span>
                                <div className="grid grid-cols-1 min-[360px]:grid-cols-2 print:grid-cols-2 gap-3">
                                    {[
                                        {
                                            testId: 'emergency-words-col-1',
                                            entries: leftWords,
                                            start: 1,
                                            end: leftWords.length,
                                        },
                                        {
                                            testId: 'emergency-words-col-2',
                                            entries: rightWords,
                                            start: leftWords.length + 1,
                                            end: words.length,
                                        },
                                    ].map((col) => (
                                        <div
                                            key={col.testId}
                                            data-testid={col.testId}
                                            className="rounded-xl border border-slate-200 bg-slate-50/70 overflow-hidden"
                                        >
                                            <div className="px-3 py-1.5 bg-slate-100/90 border-b border-slate-200 text-[10px] font-black uppercase tracking-wider text-slate-500 flex items-center justify-between">
                                                <span>
                                                    {col.start} – {col.end}
                                                </span>
                                                <span aria-hidden="true">↓</span>
                                            </div>
                                            <div className="divide-y divide-slate-200/80">
                                                {col.entries.map(({ item, index }) => (
                                                    <div
                                                        key={index}
                                                        data-testid={`emergency-word-${index}`}
                                                        className="px-2.5 py-1.5 flex items-center gap-2.5 bg-white/80"
                                                    >
                                                        <span className="inline-flex items-center justify-center w-6 h-5 rounded-md bg-slate-200/80 text-slate-700 text-[11px] font-mono font-black tabular-nums shrink-0">
                                                            {index + 1}
                                                        </span>
                                                        <span className="text-xs font-mono font-bold text-slate-900 select-all">
                                                            {item}
                                                        </span>
                                                    </div>
                                                ))}
                                            </div>
                                        </div>
                                    ))}
                                </div>
                            </div>

                            {/* Optional Passphrase Note */}
                            {kitData.hasBip39Passphrase && (
                                <div className="p-3 bg-amber-50/70 border border-amber-200 rounded-xl text-[11px] text-amber-950 space-y-1">
                                    <p className="font-medium">
                                        {t('backup.kitPassphraseOmittedHint', {
                                            wordNumber: formatPassphraseWordOrdinal(
                                                words.length,
                                                i18n.language
                                            ),
                                        })}
                                    </p>
                                </div>
                            )}

                            {/* Sync URLs & Guardians */}
                            <div className="grid grid-cols-1 sm:grid-cols-2 gap-4 text-xs pt-2 border-t border-slate-100">
                                <div>
                                    <span className="font-bold text-slate-700 block mb-1">
                                        {t('backup.emergencyKitSyncUrls')}
                                    </span>
                                    <ul className="space-y-0.5 text-slate-600 font-mono text-[11px]">
                                        {kitData.syncUrls && kitData.syncUrls.length > 0 ? (
                                            kitData.syncUrls.map((s, i) => (
                                                <li key={i} className="break-all">
                                                    {s}
                                                </li>
                                            ))
                                        ) : (
                                            <li className="italic text-slate-400">-</li>
                                        )}
                                    </ul>
                                </div>
                                <div>
                                    <span className="font-bold text-slate-700 block mb-1">
                                        {t('backup.emergencyKitGuardianNames')}
                                    </span>
                                    <ul className="space-y-0.5 text-slate-600 text-[11px]">
                                        {kitData.guardianNames && kitData.guardianNames.length > 0 ? (
                                            kitData.guardianNames.map((g, i) => (
                                                <li key={i} className="break-words">
                                                    {g}
                                                </li>
                                            ))
                                        ) : (
                                            <li className="italic text-slate-400">-</li>
                                        )}
                                    </ul>
                                </div>
                            </div>

                            {/* Recovery Instructions (included in print view too) */}
                            <div className="pt-3 border-t border-slate-100 space-y-1.5 text-xs text-slate-700">
                                <span className="font-bold text-slate-800 block">
                                    {t('backup.emergencyKitInstructionsHeading')}
                                </span>
                                <ol className="list-decimal list-inside space-y-1 text-[11px] text-slate-600">
                                    <li>{t('backup.emergencyKitInstructions1').replace(/^\d+\.\s*/, '')}</li>
                                    <li>{t('backup.emergencyKitInstructions2').replace(/^\d+\.\s*/, '')}</li>
                                    <li>{t('backup.emergencyKitInstructions3').replace(/^\d+\.\s*/, '')}</li>
                                </ol>
                            </div>
                        </div>

                        {/* Continue to confirmation step */}
                        <div className="flex justify-between items-center pt-2">
                            <Button type="button" variant="outline" onClick={onClose}>
                                {t('common.cancel')}
                            </Button>
                            <Button
                                type="button"
                                variant="primary"
                                onClick={() => setStep('confirm_word')}
                                data-testid="proceed-confirm-sheet-btn"
                                className="flex items-center gap-2"
                            >
                                <span>{t('backup.emergencyKitConfirmationTitle')}</span>
                                <ArrowRight size={16} />
                            </Button>
                        </div>
                    </div>
                )}

                {/* Step 3: Confirm 3 Control Words */}
                {!isNotRetained && step === 'confirm_word' && (
                    <form onSubmit={handleConfirmWord} className="space-y-4 animate-in fade-in duration-300">
                        <div className="p-4 bg-bg-app rounded-2xl border border-theme-subtle space-y-4">
                            <p className="text-xs font-bold text-theme-secondary">
                                {t('backup.emergencyKitConfirmationPrompt', {
                                    count: controlWordIndices.length,
                                })}
                            </p>
                            <div className="space-y-3">
                                {controlWordIndices.map((wordIndex, idx) => (
                                    <div key={wordIndex} className="space-y-1.5">
                                        <label
                                            htmlFor={`control-word-input-${wordIndex}`}
                                            className="text-[11px] font-black text-theme-light uppercase tracking-wider block"
                                        >
                                            {t('profile.verifyWord', { number: wordIndex })}
                                        </label>
                                        <Input
                                            id={`control-word-input-${wordIndex}`}
                                            type="text"
                                            value={controlWordInputs[wordIndex] || ''}
                                            onChange={(e) =>
                                                setControlWordInputs((prev) => ({
                                                    ...prev,
                                                    [wordIndex]: e.target.value,
                                                }))
                                            }
                                            placeholder={t('backup.kitVerifyPlaceholder')}
                                            data-testid={`control-word-input-${wordIndex}`}
                                            className="text-xs font-mono"
                                            autoFocus={idx === 0}
                                            autoCapitalize="none"
                                            autoCorrect="off"
                                            autoComplete="off"
                                            spellCheck={false}
                                        />
                                    </div>
                                ))}
                            </div>
                        </div>

                        <div className="flex justify-between items-center pt-2">
                            <Button
                                type="button"
                                variant="outline"
                                onClick={() => {
                                    setErrorMsg('');
                                    setStep('view_sheet');
                                }}
                                disabled={isLoading}
                            >
                                {t('common.back')}
                            </Button>
                            <Button
                                type="submit"
                                variant="primary"
                                disabled={!allControlWordsFilled || isLoading}
                                data-testid="submit-confirm-word-btn"
                                className="flex items-center gap-2"
                            >
                                <CheckCircle2 size={16} />
                                {isLoading ? t('common.loading') : t('common.confirm')}
                            </Button>
                        </div>
                    </form>
                )}

                {/* Step 4: Success confirmation */}
                {!isNotRetained && step === 'success' && (
                    <div className="space-y-4 text-center py-4 animate-in fade-in duration-300">
                        <div className="w-12 h-12 rounded-full bg-emerald-500/10 text-emerald-500 mx-auto flex items-center justify-center">
                            <CheckCircle2 size={28} />
                        </div>
                        <h4 className="text-sm font-bold text-theme-secondary">
                            {t('backup.emergencyKitConfirmedSuccess')}
                        </h4>
                        <div className="flex justify-center pt-2">
                            <Button type="button" variant="primary" onClick={onClose}>
                                {t('common.done', 'Fertig')}
                            </Button>
                        </div>
                    </div>
                )}
            </div>
        </ModalShell>
    );
};
