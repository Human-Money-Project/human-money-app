import React from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from './Button';
import { ModalShell } from './ModalShell';

export interface ConfirmationModalProps {
    isOpen: boolean;
    title: string;
    description?: React.ReactNode;
    children?: React.ReactNode;
    confirmVariant?: "primary" | "secondary" | "outline" | "danger";
    confirmText?: string;
    cancelText?: string;
    hideCancel?: boolean;
    onConfirm: () => void;
    onCancel: () => void;
    isProcessing?: boolean;
    confirmDisabled?: boolean;
}

export function ConfirmationModal({ 
    isOpen, 
    title, 
    description, 
    children,
    confirmVariant = "primary",
    confirmText, 
    cancelText, 
    hideCancel = false,
    onConfirm, 
    onCancel,
    isProcessing = false,
    confirmDisabled = false
}: ConfirmationModalProps) {
    const { t } = useTranslation();

    return (
        <ModalShell
            isOpen={isOpen}
            onClose={isProcessing ? undefined : onCancel}
            closeOnBackdrop={false}
            maxWidth="md"
            title={<h2 className="text-xl font-bold text-theme-primary mb-2">{title}</h2>}
            footer={
                <div className={hideCancel ? "flex justify-end" : "flex flex-col-reverse sm:grid sm:grid-cols-2 gap-2.5 sm:gap-3"}>
                    {!hideCancel && (
                        <Button
                            variant="secondary"
                            onClick={onCancel}
                            disabled={isProcessing}
                            className="w-full"
                        >
                            {cancelText || t('common.cancel')}
                        </Button>
                    )}
                    <Button
                        variant={confirmVariant}
                        onClick={onConfirm}
                        disabled={isProcessing || confirmDisabled}
                        className="w-full"
                    >
                        {isProcessing ? t('common.processing') : (confirmText || t('common.confirm'))}
                    </Button>
                </div>
            }
        >
            {description && (
                <div className="text-sm text-theme-light mb-3">{description}</div>
            )}
            {children}
        </ModalShell>
    );
}