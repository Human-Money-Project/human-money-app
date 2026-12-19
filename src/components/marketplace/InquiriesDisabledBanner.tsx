// src/components/marketplace/InquiriesDisabledBanner.tsx
import React, { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { AlertCircle } from 'lucide-react';
import { Button } from '../ui/Button';
import { translateError, stringifyError } from '../../utils/errorHelper';
import { logger } from '../../utils/log';

export interface InquiriesDisabledBannerProps {
    onEnableInquiries?: () => Promise<void> | void;
    testId?: string;
    className?: string;
}

/**
 * Compact amber notice shown to ad owners when inquiries from new people are disabled,
 * with an optional 1-click button to re-enable them.
 */
export const InquiriesDisabledBanner: React.FC<InquiriesDisabledBannerProps> = ({
    onEnableInquiries,
    testId = 'inquiries-disabled-banner',
    className = '',
}) => {
    const { t } = useTranslation();
    const [isEnabling, setIsEnabling] = useState(false);
    const [errorMsg, setErrorMsg] = useState<string | null>(null);

    const handleEnable = async () => {
        if (!onEnableInquiries || isEnabling) return;
        setIsEnabling(true);
        setErrorMsg(null);
        try {
            await onEnableInquiries();
        } catch (err) {
            logger.error('InquiriesDisabledBanner: failed to enable inquiries: ' + stringifyError(err));
            setErrorMsg(translateError(err, t));
        } finally {
            setIsEnabling(false);
        }
    };

    return (
        <div
            role="status"
            data-testid={testId}
            className={`p-3.5 rounded-2xl bg-amber-50 border border-amber-200 text-xs text-amber-900 space-y-2.5 ${className}`.trim()}
        >
            <div className="flex items-start gap-2.5">
                <AlertCircle size={15} className="text-amber-600 shrink-0 mt-0.5" aria-hidden="true" />
                <span className="leading-relaxed">
                    {t(
                        'marketplace.inquiriesDisabledAdBanner',
                        'Anfragen von neuen Personen über das Online-Postfach sind aktuell ausgeschaltet. Interessenten können dir auf Inserate nur schreiben, wenn sie in deinem Adressbuch stehen – oder über Kontaktdaten auf deiner Visitenkarte.',
                    )}
                </span>
            </div>
            {onEnableInquiries && (
                <div className="flex justify-end">
                    <Button
                        type="button"
                        size="xs"
                        variant="outline"
                        disabled={isEnabling}
                        onClick={() => void handleEnable()}
                        data-testid="enable-inquiries-quick-btn"
                        className="border-amber-300 bg-white text-amber-900 hover:bg-amber-100"
                    >
                        {t('marketplace.enableInquiriesBtn', 'Anfragen erlauben')}
                    </Button>
                </div>
            )}
            {errorMsg && (
                <p role="alert" className="text-[11px] text-rose-700">
                    {errorMsg}
                </p>
            )}
        </div>
    );
};

export default InquiriesDisabledBanner;
