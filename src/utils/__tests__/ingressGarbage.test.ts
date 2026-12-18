import { describe, it, expect } from 'vitest';
import type { WalletEvent } from '../../types';
import { classifyHumocoFile } from '../humocoFileClassifier';
import { normalizeWalletEventKind } from '../walletEvents';
import { formatAmount } from '../format';
import {
    buildPaymentRequestUri,
    parsePaymentRequest,
    parseCardUri,
} from '../humocoUri';
import { isStrictHttpsUrl, normalizeExternalTarget } from '../externalLinks';

const VALID_DID = 'did:key:z6MkhaXgBZDvotDkL5257faiztiGiC2QtKLGpbnnEGta2doK';

describe('AP-3 ingress garbage & boundary hardening', () => {
    it('rejects Object.prototype keys in classifyHumocoFile and normalizeWalletEventKind', () => {
        for (const protoKey of ['toString', 'constructor', '__proto__', 'valueOf', 'hasOwnProperty']) {
            const cls = classifyHumocoFile({
                fileName: 'mystery.bin',
                text: JSON.stringify({ c: protoKey }),
            });
            expect(cls).toEqual({ kind: 'unknown', source: 'unknown' });
            expect(normalizeWalletEventKind(protoKey as WalletEvent['eventType'])).toBe('unknown');
        }

        // Positive baseline: real container & wallet event keys still resolve
        expect(
            classifyHumocoFile({
                fileName: 'renamed.png',
                text: JSON.stringify({ c: 'TransactionBundle' }),
            }),
        ).toEqual({ kind: 'transfer', source: 'magic', containerType: 'TransactionBundle' });
        expect(normalizeWalletEventKind('transferSent')).toBe('sent');
    });

    it('bounds raw string text classification at 8 MiB without throwing', () => {
        const prefix = JSON.stringify({ c: 'TransactionBundle' });
        const over8MiB = prefix + ' '.repeat(8 * 1024 * 1024 + 1 - prefix.length);
        expect(over8MiB.length).toBe(8 * 1024 * 1024 + 1);
        expect(
            classifyHumocoFile({ fileName: 'huge.unknown', text: over8MiB }),
        ).toEqual({ kind: 'unknown', source: 'unknown' });

        // Exact 8 MiB boundary still parses
        const exact8MiB = prefix + ' '.repeat(8 * 1024 * 1024 - prefix.length);
        expect(exact8MiB.length).toBe(8 * 1024 * 1024);
        expect(
            classifyHumocoFile({ fileName: 'exact.unknown', text: exact8MiB }),
        ).toEqual({ kind: 'transfer', source: 'magic', containerType: 'TransactionBundle' });
    });

    it('rejects non-finite and partial numeric strings in formatAmount', () => {
        expect(formatAmount('Infinity')).toBe('Infinity');
        expect(formatAmount('-Infinity')).toBe('-Infinity');
        expect(formatAmount('NaN')).toBe('NaN');
        expect(formatAmount('12abc')).toBe('12abc');
        expect(formatAmount('1e309')).toBe('1e309');
        expect(formatAmount(Number.POSITIVE_INFINITY)).toBe('Infinity');

        // Positive baseline
        expect(formatAmount('12.5')).toMatch(/12[.,]50/);
    });

    it('rejects malformed, negative, zero, scientific, and >64-char amounts in parsePaymentRequest and avoids silent 16-char truncation', () => {
        for (const badAmount of ['NaN', 'Infinity', '-10', '0', '0.00', '1e30', '12abc', '1'.repeat(65)]) {
            const uri = `humoco://pay?to=${encodeURIComponent(VALID_DID)}&amount=${encodeURIComponent(badAmount)}&unit=Minuto&v=1`;
            expect(parsePaymentRequest(uri)).toBeNull();
        }

        // 17-digit valid amount must NOT be truncated silently to 16 chars
        const seventeenDigits = '10000000000000000';
        expect(seventeenDigits.length).toBe(17);
        const built = buildPaymentRequestUri({
            to: VALID_DID,
            amount: seventeenDigits,
            unit: 'Minuto',
        });
        expect(parsePaymentRequest(built)?.amount).toBe(seventeenDigits);

        // 64-char valid amount passes, 65-char is dropped on build and rejected on parse
        const sixtyFourDigits = '1' + '0'.repeat(63);
        const built64 = buildPaymentRequestUri({
            to: VALID_DID,
            amount: sixtyFourDigits,
            unit: 'Minuto',
        });
        expect(parsePaymentRequest(built64)?.amount).toBe(sixtyFourDigits);
    });

    it('rejects control & BiDi override chars in payment URIs while permitting umlauts, emojis, and international scripts', () => {
        for (const badText of [
            'Alice\u202EBob',
            'Pay\u2066Trap',
            'Null\x00Byte',
            'Bell\x07',
            'Del\x7F',
        ]) {
            const uri = `humoco://pay?to=${encodeURIComponent(VALID_DID)}&name=${encodeURIComponent(badText)}&v=1`;
            expect(parsePaymentRequest(uri)).toBeNull();
        }

        const intlUri = buildPaymentRequestUri({
            to: VALID_DID,
            name: 'Bäckerei Müller 🥖 日本語 مرحبا',
            unit: 'Minuto',
            amount: '12,50',
            note: 'Brötchen & Café\nDanke!',
        });
        const parsed = parsePaymentRequest(intlUri);
        expect(parsed).not.toBeNull();
        expect(parsed?.name).toBe('Bäckerei Müller 🥖 日本語 مرحبا');
        expect(parsed?.amount).toBe('12.50');
        expect(parsed?.note).toBe('Brötchen & Café\nDanke!');
    });

    it('rejects oversized >256 KiB humoco://card env payload before atob', () => {
        const oversizedEnv = 'A'.repeat(256 * 1024 + 1);
        const parsed = parseCardUri(`humoco://card?env=${oversizedEnv}`);
        expect(parsed).toBeNull();
    });

    it('D-01 blocks loopback, 0.0.0.0, link-local, and cloud metadata hosts while keeping normal http(s) and LAN links allowed', () => {
        for (const blocked of [
            'http://169.254.169.254/latest/meta-data',
            'https://169.254.0.1/',
            'http://[fe80::1]/',
            'http://localhost:8080/login',
            'http://localhost.:8080/login',
            'http://sub.localhost/test',
            'https://sub.localhost./test',
            'http://127.0.0.1:18081/',
            'http://0.0.0.0:3000/',
            'http://[::1]:8080/',
            'http://[::ffff:127.0.0.1]/',
            'http://[::ffff:169.254.169.254]/',
        ]) {
            expect(normalizeExternalTarget(blocked, 'url')).toBeNull();
        }

        for (const blockedStrictHttps of [
            'https://169.254.169.254/latest/meta-data',
            'https://127.0.0.1:8080/admin',
            'https://0.0.0.0/',
            'https://sub.localhost/login',
            'https://localhost./login',
        ]) {
            expect(isStrictHttpsUrl(blockedStrictHttps)).toBe(false);
        }
        expect(isStrictHttpsUrl('https://hofladen.example.org/info')).toBe(true);

        expect(normalizeExternalTarget('https://hofladen.example.org/info', 'url')).toEqual({
            uri: 'https://hofladen.example.org/info',
            copyValue: 'https://hofladen.example.org/info',
        });
        expect(normalizeExternalTarget('http://192.168.1.42:8080/shop', 'url')).toEqual({
            uri: 'http://192.168.1.42:8080/shop',
            copyValue: 'http://192.168.1.42:8080/shop',
        });
    });
});
