// src/components/marketplace/RenewAdModal.tsx
import React, { useState, useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { Clock, RefreshCw } from 'lucide-react';
import { FrontendMyAd } from '../../types';
import { ModalShell } from '../ui/ModalShell';
import { Button } from '../ui/Button';
import { translateError } from '../../utils/errorHelper';

export interface RenewAdModalProps {
    isOpen: boolean;
    onClose: () => void;
    ad: FrontendMyAd | null;
    onRenew: (id: string, durationDays: number) => Promise<void>;
}

export const RenewAdModal: React.FC<RenewAdModalProps> = ({
    isOpen,
    onClose,
    ad,
    onRenew,
}) => {
    const { t } = useTranslation();
    const [durationDays, setDurationDays] = useState<number>(90);
    const [isSubmitting, setIsSubmitting] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const isMountedRef = useRef(true);
    const modalGenRef = useRef(0);

    useEffect(() => {
        isMountedRef.current = true;
        return () => {
            isMountedRef.current = false;
        };
    }, []);

    const adId = ad?.id;
    const adStatus = ad?.status;
    const adDaysLeft = ad?.daysLeft;

    useEffect(() => {
        modalGenRef.current += 1;
        const defaultDays = adStatus && adStatus !== 'expired' && (adDaysLeft ?? 0) >= 90 ? 180 : 90;
        setDurationDays(defaultDays);
        setError(null);
        setIsSubmitting(false);
    }, [isOpen, adId, adStatus, adDaysLeft]);

    if (!ad) return null;

    const targetExpiryDate = new Date(Date.now() + durationDays * 86_400 * 1000).toLocaleDateString();
    const isSelectedDurationDisabled = ad.status !== 'expired' && durationDays <= ad.daysLeft;

    const handleConfirm = async () => {
        if (isSubmitting || isSelectedDurationDisabled) return;
        const gen = modalGenRef.current;
        setIsSubmitting(true);
        setError(null);
        try {
            await onRenew(ad.id, durationDays);
            if (!isMountedRef.current || modalGenRef.current !== gen) return;
            onClose();
        } catch (err) {
            if (!isMountedRef.current || modalGenRef.current !== gen) return;
            setError(translateError(err, t));
        } finally {
            if (isMountedRef.current && modalGenRef.current === gen) {
                setIsSubmitting(false);
            }
        }
    };

    return (
        <ModalShell
            isOpen={isOpen}
            onClose={onClose}
            maxWidth="sm"
            title={
                <div className="flex items-center gap-2.5">
                    <div className="w-9 h-9 rounded-xl bg-theme-primary/10 text-theme-primary flex items-center justify-center shrink-0">
                        <RefreshCw size={18} />
                    </div>
                    <div className="min-w-0 flex-1">
                        <h2 className="text-base font-bold text-theme-secondary">
                            {ad.status === 'expired'
                                ? t('marketplace.republishAdTitle', 'Inserat erneut veröffentlichen')
                                : t('marketplace.renewAdTitle', 'Inserat verlängern')}
                        </h2>
                        <p className="text-xs text-theme-light truncate">{ad.title}</p>
                    </div>
                </div>
            }
            footer={
                <div className="flex flex-wrap items-center justify-end gap-2 w-full">
                    <Button variant="secondary" onClick={onClose} disabled={isSubmitting} size="sm">
                        {t('common.cancel', 'Abbrechen')}
                    </Button>
                    <Button variant="primary" onClick={handleConfirm} disabled={isSubmitting || isSelectedDurationDisabled} size="sm">
                        {isSubmitting ? t('common.saving', 'Speichern...') : t('marketplace.renewConfirmBtn', 'Jetzt verlängern')}
                    </Button>
                </div>
            }
        >
            <div className="space-y-4 pt-2">
                {error && (
                    <div className="text-xs p-3 rounded-xl bg-rose-50 text-rose-800 border border-rose-200">
                        {error}
                    </div>
                )}

                <div className="space-y-2">
                    <label className="text-[11px] font-black text-theme-light uppercase tracking-wider block">
                        {t('marketplace.renewDurationLabel', 'Verlängerungsdauer')}
                    </label>
                    <div role="tablist" className="grid grid-cols-1 sm:grid-cols-3 gap-1 p-1 rounded-xl bg-bg-app border border-theme-subtle">
                        {[
                            { days: 30, label: t('marketplace.duration30Days', '30 Tage') },
                            { days: 90, label: t('marketplace.duration90Days', '90 Tage') },
                            { days: 180, label: t('marketplace.duration180Days', '180 Tage') },
                        ].map((option) => {
                            const wouldShorten = ad.status !== 'expired' && option.days <= ad.daysLeft;
                            const isSelected = durationDays === option.days;
                            return (
                                <button
                                    key={option.days}
                                    type="button"
                                    role="tab"
                                    aria-selected={isSelected}
                                    disabled={wouldShorten}
                                    onClick={() => setDurationDays(option.days)}
                                    data-testid={`renew-duration-${option.days}`}
                                    className={`px-2 py-2 rounded-lg text-xs font-bold transition-all ${
                                        wouldShorten
                                            ? 'text-theme-light/50 cursor-not-allowed'
                                            : isSelected
                                                ? 'bg-white text-theme-primary shadow-xs cursor-pointer'
                                                : 'text-theme-light hover:text-theme-secondary cursor-pointer'
                                    }`}
                                >
                                    {option.label}
                                </button>
                            );
                        })}
                    </div>
                </div>

                {/* Live preview banner */}
                <div className="p-3.5 rounded-xl bg-theme-primary/5 border border-theme-primary/15 flex items-center gap-2.5 text-xs text-theme-secondary">
                    <Clock size={16} className="text-theme-primary shrink-0" />
                    <span>
                        {t('marketplace.renewLivePreview', 'Neues Ablaufdatum: {{date}} (noch {{days}} Tage)', {
                            date: targetExpiryDate,
                            days: durationDays,
                        })}
                    </span>
                </div>
            </div>
        </ModalShell>
    );
};
