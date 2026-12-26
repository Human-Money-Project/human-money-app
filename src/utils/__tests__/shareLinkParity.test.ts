import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import {
  extractHumocoDeepLink,
  MAX_SCREEN_QR_BYTES,
  normalizeShareLink,
  parseCellUri,
  parseContactCard,
  parsePaymentRequest,
  parseSyncUri,
  selectQrShareUri,
  SHARE_LINK_BASE_URL,
  WEB_SHARE_LINK_TYPES,
  wrapShareLink,
} from '../humocoUri';

interface VectorFile {
  base_url: string;
  allowed_types: string[];
  valid_roundtrips: Array<{
    name: string;
    kind: string;
    canonical_humoco_uri: string;
    web_share_uri: string;
  }>;
  embedded_chat_cases: Array<{
    name: string;
    input: string;
    expected_canonical: string;
  }>;
  reject_cases: Array<{
    name: string;
    input: string;
  }>;
}

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const vectorsPath = path.resolve(
  __dirname,
  '..',
  '..',
  '..',
  'crates',
  'humoco-market',
  'tests',
  'fixtures',
  'share_link_vectors.json',
);
const vectors = JSON.parse(fs.readFileSync(vectorsPath, 'utf-8')) as VectorFile;

describe('share_link cross-layer parity (TS ↔ Rust ↔ hmon.me)', () => {
  it('matches canonical base URL and exact 6-type allowlist', () => {
    expect(SHARE_LINK_BASE_URL).toBe(vectors.base_url);
    expect([...WEB_SHARE_LINK_TYPES]).toEqual(vectors.allowed_types);
  });

  it('roundtrips every valid vector identically in both directions', () => {
    for (const v of vectors.valid_roundtrips) {
      expect(normalizeShareLink(v.web_share_uri), v.name).toBe(v.canonical_humoco_uri);
      expect(extractHumocoDeepLink(v.web_share_uri), v.name).toBe(v.canonical_humoco_uri);
      expect(wrapShareLink(v.canonical_humoco_uri), v.name).toBe(v.web_share_uri);
    }
  });

  it('extracts embedded and line-wrapped chat links cleanly', () => {
    for (const v of vectors.embedded_chat_cases) {
      expect(normalizeShareLink(v.input), v.name).toBe(v.expected_canonical);
      expect(extractHumocoDeepLink(v.input), v.name).toBe(v.expected_canonical);
    }
  });

  it('rejects every spoofed, malformed, oversized, and excluded link', () => {
    for (const v of vectors.reject_cases) {
      expect(normalizeShareLink(v.input), v.name).toBeNull();
      expect(extractHumocoDeepLink(v.input), v.name).toBeNull();
    }
  });

  it('parses hmon.me share links directly in feature parsers', () => {
    const contactVec = vectors.valid_roundtrips.find((v) => v.name === 'contact_with_sync_ps_pt')!;
    const payVec = vectors.valid_roundtrips.find((v) => v.name === 'pay_with_umlauts_and_note')!;
    const syncVec = vectors.valid_roundtrips.find((v) => v.name === 'sync_single_server')!;
    const cellVec = vectors.valid_roundtrips.find((v) => v.name === 'cell_with_claim_code')!;

    expect(parseContactCard(contactVec.web_share_uri)?.name).toBe('Alice Müller');
    expect(parsePaymentRequest(payVec.web_share_uri)?.note).toBe('Brötchen & Kaffee');
    expect(parseSyncUri(syncVec.web_share_uri)?.url).toBe('https://postfach.example.org/sync.php');
    expect(parseCellUri(cellVec.web_share_uri)?.claimCode).toBe('INVITE-2026');
  });

  it('enforces excluded wrap types and exact QR fallback boundary', () => {
    expect(
      wrapShareLink('humoco://kit?v=1&ent=00112233445566778899aabbccddeeff&lang=1&pass=0&sync=W10'),
    ).toBeNull();
    expect(wrapShareLink('humoco://peer?v=1&addrs=192.168.1.5:45123')).toBeNull();
    expect(wrapShareLink('humoco://card?env=eyJhIjoxfQ')).toBeNull();
    expect(
      wrapShareLink('humoco://recovery-reply?v=1&v=1&data=DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD'),
    ).toBeNull();

    const syncUri = 'humoco://sync?url=https%3A%2F%2Fpostfach.example.org';
    const webUri = wrapShareLink(syncUri)!;
    expect(webUri.length).toBeLessThanOrEqual(MAX_SCREEN_QR_BYTES);
    expect(selectQrShareUri(syncUri, MAX_SCREEN_QR_BYTES)).toBe(webUri);
    expect(selectQrShareUri(syncUri, webUri.length)).toBe(webUri);
    expect(selectQrShareUri(syncUri, webUri.length - 1)).toBe(syncUri);

    const kitUri = 'humoco://kit?v=1&ent=00112233445566778899aabbccddeeff&lang=1&pass=0&sync=W10';
    expect(selectQrShareUri(kitUri, 850)).toBe(kitUri);
  });
});
