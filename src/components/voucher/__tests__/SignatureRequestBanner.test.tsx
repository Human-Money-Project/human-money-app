import { render, screen, fireEvent } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { SignatureRequestBanner } from '../SignatureRequestBanner';

describe('SignatureRequestBanner', () => {
    it('hides prominent import button and shows 2-step hint when no request was sent yet', () => {
        const onRequest = vi.fn();
        const onImport = vi.fn();

        render(
            <SignatureRequestBanner
                onAction={onRequest}
                onImportSignature={onImport}
                hasSentRequests={false}
            />,
        );

        expect(screen.getByTestId('request-signatures-btn')).toBeInTheDocument();
        expect(screen.getByTestId('voucher-sign-steps-hint')).toBeInTheDocument();
        expect(screen.queryByTestId('import-signature-btn')).not.toBeInTheDocument();

        const secondaryLink = screen.getByTestId('import-signature-secondary-link');
        fireEvent.click(secondaryLink);
        expect(onImport).toHaveBeenCalledTimes(1);
    });

    it('renders import button secondary after request button once a request was sent', () => {
        render(
            <SignatureRequestBanner
                onAction={vi.fn()}
                onImportSignature={vi.fn()}
                hasSentRequests={true}
            />,
        );

        const requestBtn = screen.getByTestId('request-signatures-btn');
        const importBtn = screen.getByTestId('import-signature-btn');
        expect(screen.queryByTestId('voucher-sign-steps-hint')).not.toBeInTheDocument();
        expect(
            requestBtn.compareDocumentPosition(importBtn) & Node.DOCUMENT_POSITION_FOLLOWING,
        ).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    });
});
