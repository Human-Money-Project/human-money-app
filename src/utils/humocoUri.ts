/**
 * Utilities for building and parsing Human Money custom desktop URIs and text templates.
 * 
 * Supports:
 * - Contact cards: humoco://contact?did=...&name=...
 * - Payment requests: humoco://pay?to=...&amount=...&unit=...&std=...&note=...
 * - Market contact cards: humoco://card?c=<card_wire>[&h=<hops>]
 */

import type { TFunction } from 'i18next';
import type { FrontendSyncDescriptor } from '../types/market';
import { NON_NEGATIVE_DECIMAL_RE } from './format';
import { normalizeGeoList } from './geoUtils';
import { formatShortSyncUrl, isSyncListJsonUrl } from './syncUrl';
import { isValidSlotHex64 } from './syncCapability';

/** Canonical base URL for messenger-safe, zero-knowledge share links. */
export const SHARE_LINK_BASE_URL = 'https://hmon.me';
const SHARE_LINK_HOST = 'hmon.me';
export const MAX_WEB_SHARE_FRAGMENT_CHARS = 8192;
export const MAX_MESSENGER_SHARE_LINK_CHARS = 2000;
export const MAX_SCREEN_QR_BYTES = 550;

/**
 * Exact 6-path allowlist published on `https://hmon.me`.
 * `kit` (wallet master key!), `peer` (local RFC1918 LAN), and `card` (size/KISS) are excluded.
 */
export const WEB_SHARE_LINK_TYPES = [
  'contact',
  'pay',
  'sync',
  'cell',
  'recovery-req',
  'recovery-reply',
] as const;

const WEB_SHARE_LINK_TYPE_SET = new Set<string>(WEB_SHARE_LINK_TYPES);
const ALL_EXTERNAL_HUMOCO_TYPES = new Set<string>([
  ...WEB_SHARE_LINK_TYPES,
  'kit',
  'card',
  'peer',
]);
const BASE64URL_NO_PAD_RE = /^[A-Za-z0-9_-]+$/;

const POST_SLOT_ID_B64_RE = /^[A-Za-z0-9_-]{43}$/;
const POST_OPEN_TOKEN_B64_RE = /^[A-Za-z0-9_-]{22}$/;

export interface ContactCardParams {
  did: string;
  name?: string;
  syncUrls?: string[];
  postSlotIdB64?: string;
  postOpenTokenB64?: string;
}

export interface ParsedContactCard {
  did: string;
  name?: string;
  syncUrls?: string[];
  postSlotIdB64?: string;
  postOpenTokenB64?: string;
}

export interface PaymentRequestParams {
  to: string;
  name?: string;
  standardUuid?: string;
  standardName?: string;
  unit?: string;
  amount?: string | number;
  note?: string;
  isTest?: boolean;
  geo?: string[];
  postSlotIdB64?: string;
  postOpenTokenB64?: string;
}

export interface ParsedPaymentRequest {
  to: string;
  name?: string;
  standardUuid?: string;
  standardName?: string;
  unit?: string;
  amount?: string;
  note?: string;
  isTest?: boolean;
  geo?: string[];
  postSlotIdB64?: string;
  postOpenTokenB64?: string;
}

const CONTACT_URI_REGEX = /(?<![A-Za-z0-9/._-])humoco:\/\/contact\?([^\s<>"'`„“”‚‘’«»‹›#]+)/i;
const PAY_URI_REGEX = /(?<![A-Za-z0-9/._-])humoco:\/\/pay\?([^\s<>"'`„“”‚‘’«»‹›#]+)/i;
const CARD_URI_REGEX = /(?<![A-Za-z0-9/._-])humoco:\/\/card\?([^\s<>"'`„“”‚‘’«»‹›#]+)/i;
const SYNC_URI_REGEX = /(?<![A-Za-z0-9/._-])humoco:\/\/sync\?([^\s<>"'`„“”‚‘’«»‹›#]+)/i;
const CELL_URI_REGEX = /(?<![A-Za-z0-9/._-])humoco:\/\/cell\?([^\s<>"'`„“”‚‘’«»‹›#]+)/i;

const TRAILING_PUNCT_REGEX = /[.,;:!?)\]"'>`„“”‚‘’«»‹›]+$/;
const CONTINUATION_LINE_REGEX = /^[A-Za-z0-9\-_=+&%.:/@~]+$/;
const GREETING_WORDS = new Set([
  'danke',
  'hallo',
  'bitte',
  'ciao',
  'ok',
  'lg',
  'mfg',
  'cheers',
  'thanks',
  'regards',
  'gruesse',
  'grüße',
]);

function normalizeCopiedText(raw: string): string {
  return raw
    .replace(/[\u200B-\u200D\uFEFF]/g, '')
    .replace(/\u00A0/g, ' ');
}

export function isWrappedUriContinuationLine(line: string, prevLineLength: number): boolean {
  if (!line) return false;
  const stripped = line.replace(TRAILING_PUNCT_REGEX, '');
  if (!stripped || !CONTINUATION_LINE_REGEX.test(stripped)) return false;
  if (/[!?]$/.test(line) && /^[A-Za-z.]+$/.test(stripped) && stripped.length < 32) return false;
  if (/^[A-Za-z]+$/.test(stripped)) {
    const lower = stripped.toLowerCase();
    if (GREETING_WORDS.has(lower)) return false;
    if (
      /^[A-Z][a-z]+$/.test(stripped) &&
      stripped.length >= 3 &&
      stripped.length < 24 &&
      (/[.,:;]$/.test(line) || prevLineLength < 48)
    ) {
      return false;
    }
    if (stripped.length < 16 && prevLineLength < 45) return false;
  }
  return true;
}

function stripTrailingPunctuation(query: string): string {
  return query.replace(TRAILING_PUNCT_REGEX, '');
}

export function unwrapHumocoUriLines(input: string, schemePrefix: string): string {
  const cleaned = normalizeCopiedText(input);
  const escapedScheme = schemePrefix.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const startRegex = new RegExp(`(?<![A-Za-z0-9/._-])(${escapedScheme})`, 'i');
  const startMatch = cleaned.match(startRegex);
  if (!startMatch || startMatch.index === undefined) return cleaned;
  const idx = startMatch.index;
  const slice = cleaned.slice(idx);
  const lines = slice.split(/\r?\n/);
  let joined = (lines[0] || '').trim();
  let prevLineLen = joined.length;
  for (let i = 1; i < lines.length; i++) {
    const line = lines[i].trim();
    if (isWrappedUriContinuationLine(line, prevLineLen)) {
      joined += line;
      prevLineLen = line.length;
    } else {
      break;
    }
  }
  return joined;
}

export interface ParsedCardUri {
  cardWire: string;
  hops: number;
  envelopeJson?: string;
}

export interface ParsedSyncUri {
  url: string;
  isList: boolean;
}

export interface ParsedCellUri {
  networkId: string;
  bootstrapUrl: string;
  claimCode?: string;
  preferredServerId?: number;
  cellNameHint?: string;
}

export type ParsedHumocoInput =
  | { kind: 'payment'; payment: ParsedPaymentRequest; uri: string }
  | { kind: 'card'; card: ParsedCardUri; payload: string }
  | { kind: 'contact'; contact: ParsedContactCard }
  | { kind: 'sync'; sync: ParsedSyncUri }
  | { kind: 'cell'; cell: ParsedCellUri }
  | { kind: 'did'; did: string };

const DEEPLINK_PATTERN =
  /(?<![A-Za-z0-9/._-])(humoco:\/\/(?:cell|recovery-reply|kit|recovery-req|card|pay|contact|sync|peer)[^\s"'`<>„“”‚‘’«»‹›)#]+)/i;

function encodeUtf8ToBase64UrlNoPad(value: string): string | null {
  if (typeof globalThis.btoa !== 'function') return null;
  const bytes = new TextEncoder().encode(value);
  let bin = '';
  for (let i = 0; i < bytes.length; i += 1) {
    bin += String.fromCharCode(bytes[i]);
  }
  return globalThis
    .btoa(bin)
    .replace(/\+/g, '-')
    .replace(/\//g, '_')
    .replace(/=+$/, '');
}

function isStrictUnpaddedBase64Url(raw: string): boolean {
  return (
    raw.length > 0 &&
    raw.length <= MAX_WEB_SHARE_FRAGMENT_CHARS &&
    raw.length % 4 !== 1 &&
    BASE64URL_NO_PAD_RE.test(raw)
  );
}

function hasAnyControlOrBidi(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (
      code <= 0x1f ||
      code === 0x7f ||
      (code >= 0x202a && code <= 0x202e) ||
      (code >= 0x2066 && code <= 0x2069)
    ) {
      return true;
    }
  }
  return false;
}

function decodeStrictBase64UrlUtf8(raw: string): string | null {
  if (!isStrictUnpaddedBase64Url(raw) || typeof globalThis.atob !== 'function') {
    return null;
  }
  try {
    const b64 = raw.replace(/-/g, '+').replace(/_/g, '/');
    const padLen = (4 - (b64.length % 4)) % 4;
    const binStr = globalThis.atob(b64 + '='.repeat(padLen));
    if (!binStr) return null;
    const bytes = new Uint8Array(binStr.length);
    for (let i = 0; i < binStr.length; i += 1) {
      bytes[i] = binStr.charCodeAt(i);
    }
    const decoded = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    if (!decoded || hasAnyControlOrBidi(decoded)) {
      return null;
    }
    return decoded;
  } catch {
    return null;
  }
}

function isBoundaryBeforeScheme(prefix: string): boolean {
  if (!prefix) return true;
  const prev = prefix[prefix.length - 1];
  return !/[A-Za-z0-9/._:-]/.test(prev);
}

function unwrapShareUriFromIndex(cleaned: string, startIdx: number): string {
  const slice = cleaned.slice(startIdx);
  const lines = slice.split(/\r?\n/);
  let joined = (lines[0] || '').trim();
  let prevLineLen = joined.length;
  for (let i = 1; i < lines.length; i += 1) {
    const line = lines[i].trim();
    if (isWrappedUriContinuationLine(line, prevLineLen)) {
      joined += line;
      prevLineLen = line.length;
    } else {
      break;
    }
  }
  return joined;
}

function stripTokenEnd(value: string): string {
  const cut = value.search(/[\s"'`<>„“”‚‘’«»‹›]/);
  const sliced = cut >= 0 ? value.slice(0, cut) : value;
  return stripTrailingPunctuation(sliced);
}

function parseWebShareCandidate(candidate: string): string | null {
  const httpsPrefix = 'https://';
  if (!candidate.toLowerCase().startsWith(httpsPrefix)) {
    return null;
  }
  const rest = candidate.slice(httpsPrefix.length);
  const hostEnd = rest.indexOf('/');
  if (hostEnd <= 0) return null;
  const authority = rest.slice(0, hostEnd);
  if (authority.toLowerCase() !== SHARE_LINK_HOST) {
    return null;
  }

  const pathAndFrag = rest.slice(hostEnd + 1);
  const hashPos = pathAndFrag.indexOf('#');
  if (hashPos <= 0) return null;
  const path = pathAndFrag.slice(0, hashPos);
  if (path.includes('?') || path.includes('/')) {
    return null;
  }

  const kind = path.toLowerCase();
  if (!WEB_SHARE_LINK_TYPE_SET.has(kind)) {
    return null;
  }

  const fragment = pathAndFrag.slice(hashPos + 1);
  if (fragment.includes('#') || !isStrictUnpaddedBase64Url(fragment)) {
    return null;
  }

  if (kind === 'recovery-reply') {
    if (fragment.length < 32 || typeof globalThis.atob !== 'function') {
      return null;
    }
    try {
      const b64 = fragment.replace(/-/g, '+').replace(/_/g, '/');
      const padLen = (4 - (b64.length % 4)) % 4;
      const bin = globalThis.atob(b64 + '='.repeat(padLen));
      if (!bin) return null;
    } catch {
      return null;
    }
    const maybeText = decodeStrictBase64UrlUtf8(fragment);
    if (maybeText) {
      const lowerText = maybeText.toLowerCase();
      if (lowerText.startsWith('v=') && lowerText.includes('&data=')) {
        return null;
      }
    }
    return `humoco://recovery-reply?v=1&data=${fragment}`;
  }

  const decodedQuery = decodeStrictBase64UrlUtf8(fragment);
  if (!decodedQuery || !decodedQuery.includes('=')) {
    return null;
  }
  return `humoco://${kind}?${decodedQuery}`;
}

function findWebShareLink(cleaned: string): string | null {
  const lower = cleaned.toLowerCase();
  const needle = `https://${SHARE_LINK_HOST}/`;
  let offset = 0;
  while (true) {
    const idx = lower.indexOf(needle, offset);
    if (idx === -1) break;
    if (isBoundaryBeforeScheme(cleaned.slice(0, idx))) {
      const unwrapped = unwrapShareUriFromIndex(cleaned, idx);
      const token = stripTokenEnd(unwrapped);
      const canonical = parseWebShareCandidate(token);
      if (canonical) return canonical;
    }
    offset = idx + needle.length;
  }
  return null;
}

/**
 * Normalizes an incoming share link (or chat message containing one) into a canonical
 * `humoco://<typ>?...` URI. Accepts `https://hmon.me/<allowlisted-6-types>#<base64url>`
 * (fail-closed) and `humoco://<external-9-types>?...` (offline/fallback coexistence).
 * Strictly rejects `https://hmon.me/kit#...`, `/peer#...`, `/card#...`, non-HTTPS,
 * spoofed hosts/ports/userinfo, queries before `#`, invalid/padded/oversized base64url,
 * and control/bidi characters.
 */
export function normalizeShareLink(raw?: string | null): string | null {
  if (!raw || typeof raw !== 'string') return null;
  const cleaned = normalizeCopiedText(raw).trim();
  if (!cleaned) return null;

  const web = findWebShareLink(cleaned);
  if (web) return web;

  const lower = cleaned.toLowerCase();
  const needle = 'humoco://';
  let offset = 0;
  while (true) {
    const idx = lower.indexOf(needle, offset);
    if (idx === -1) break;
    if (isBoundaryBeforeScheme(cleaned.slice(0, idx))) {
      const unwrapped = unwrapShareUriFromIndex(cleaned, idx);
      const token = stripTokenEnd(unwrapped);
      const afterScheme = token.slice(needle.length);
      const sepMatch = afterScheme.search(/[?#]/);
      const kindEnd = sepMatch >= 0 ? sepMatch : afterScheme.length;
      const kind = afterScheme.slice(0, kindEnd).toLowerCase();
      if (ALL_EXTERNAL_HUMOCO_TYPES.has(kind)) {
        const rest = afterScheme.slice(kindEnd);
        const queryPart = rest.includes('#') ? rest.slice(0, rest.indexOf('#')) : rest;
        const canonical = `humoco://${kind}${queryPart}`;
        if (!hasAnyControlOrBidi(canonical)) {
          return canonical;
        }
      }
    }
    offset = idx + needle.length;
  }
  return null;
}

/**
 * Wraps a canonical `humoco://<typ>?<query>` URI as `https://hmon.me/<typ>#<payload>`
 * for the 6 allowlisted types. Returns `null` for excluded types (`kit`, `peer`, `card`).
 */
export function wrapShareLink(canonicalHumocoUri: string): string | null {
  if (!canonicalHumocoUri || typeof canonicalHumocoUri !== 'string') return null;
  const trimmed = canonicalHumocoUri.trim();
  const prefix = 'humoco://';
  if (!trimmed.toLowerCase().startsWith(prefix)) return null;
  const rest = trimmed.slice(prefix.length);
  const qPos = rest.indexOf('?');
  if (qPos <= 0) return null;
  const kind = rest.slice(0, qPos).toLowerCase();
  if (!WEB_SHARE_LINK_TYPE_SET.has(kind)) return null;
  const query = rest.slice(qPos + 1);
  if (!query || query.includes('#') || hasAnyControlOrBidi(query)) {
    return null;
  }

  if (kind === 'recovery-reply') {
    const params = new URLSearchParams(query);
    let keys = 0;
    for (const k of params.keys()) {
      if (k !== 'v' && k !== 'data') return null;
      keys += 1;
    }
    if (keys !== 2 || params.get('v') !== '1') return null;
    const data = params.get('data') ?? '';
    if (!isStrictUnpaddedBase64Url(data) || data.length < 32 || typeof globalThis.atob !== 'function') {
      return null;
    }
    try {
      const b64 = data.replace(/-/g, '+').replace(/_/g, '/');
      const padLen = (4 - (b64.length % 4)) % 4;
      const bin = globalThis.atob(b64 + '='.repeat(padLen));
      if (!bin) return null;
    } catch {
      return null;
    }
    const maybeWrapped = decodeStrictBase64UrlUtf8(data);
    if (maybeWrapped) {
      const lowerWrapped = maybeWrapped.toLowerCase();
      if (lowerWrapped.startsWith('v=') && lowerWrapped.includes('&data=')) {
        return null;
      }
    }
    return `${SHARE_LINK_BASE_URL}/recovery-reply#${data}`;
  }

  const encoded = encodeUtf8ToBase64UrlNoPad(query);
  if (!encoded || encoded.length > MAX_WEB_SHARE_FRAGMENT_CHARS) return null;
  return `${SHARE_LINK_BASE_URL}/${kind}#${encoded}`;
}

/**
 * Selects the optimal URI for local QR rendering: prefers `https://hmon.me/<typ>#<payload>`
 * when it fits within `maxQrBytes`, falling back to compact `humoco://<typ>?...` otherwise.
 */
export function selectQrShareUri(
  canonicalHumocoUri: string,
  maxQrBytes = MAX_SCREEN_QR_BYTES,
): string {
  const web = wrapShareLink(canonicalHumocoUri);
  if (web && web.length <= maxQrBytes) {
    return web;
  }
  return canonicalHumocoUri;
}

function hasAllowedSyncSchemeOrHost(raw: string): boolean {
  if (raw.includes('://')) {
    return /^https?:\/\//i.test(raw);
  }
  // Reject non-HTTP URI schemes without slashes (e.g. javascript:, data:, mailto:, file:/...)
  // while preserving bare host:port inputs like sync.example.org:8443 or localhost:8080.
  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(raw) && !/^[a-zA-Z0-9.-]+:\d+(?:[/?#]|$)/.test(raw)) {
    return false;
  }
  return true;
}

function compactSyncUrlForUri(raw: string): string {
  const trimmed = raw.trim();
  const withoutHttps = trimmed.replace(/^https:\/\//i, '');
  return withoutHttps.replace(/\/+$/, '').replace(/\/sync\.php$/i, '').replace(/\/+$/, '');
}

/**
 * Builds a canonical humoco://contact URI with optional name and up to 3 compact sync URLs.
 */
export function buildContactUri({
  did,
  name,
  syncUrls,
  postSlotIdB64,
  postOpenTokenB64,
}: ContactCardParams): string {
  const cleanDid = did.trim();
  const cleanName = name?.trim();

  const params = new URLSearchParams();
  params.set('did', cleanDid);
  if (cleanName) {
    params.set('name', cleanName);
  }
  if (syncUrls && syncUrls.length > 0) {
    const valid = syncUrls
      .map(s => s.trim())
      .filter(s => s.length > 0 && hasAllowedSyncSchemeOrHost(s))
      .map(compactSyncUrlForUri)
      .filter(Boolean)
      .slice(0, 3);
    for (const url of valid) {
      params.append('sync', url);
    }
  }
  if (postSlotIdB64 && POST_SLOT_ID_B64_RE.test(postSlotIdB64.trim())) {
    params.set('ps', postSlotIdB64.trim());
  }
  if (postOpenTokenB64 && POST_OPEN_TOKEN_B64_RE.test(postOpenTokenB64.trim())) {
    params.set('pt', postOpenTokenB64.trim());
  }

  return `humoco://contact?${params.toString().replace(/\+/g, '%20').replace(/\(/g, '%28').replace(/\)/g, '%29')}`;
}

function stripSurroundingWrappers(value: string): string {
  return value
    .trim()
    .replace(/^["'`„“”‚‘’«»‹›<([]+/, '')
    .replace(/["'`„“”‚‘’«»‹›>)\],.;:!?]+$/, '')
    .trim();
}

function canonicalizeUserIdCandidate(value: string): string {
  const cleaned = stripSurroundingWrappers(value);
  if (!cleaned) return '';

  if (/^did:key:/i.test(cleaned)) {
    return `did:key:${cleaned.slice(8)}`;
  }
  return cleaned;
}

export function isValidUserIdFormat(id: string): boolean {
  return /^did:key:z[1-9A-HJ-NP-Za-km-z]{32,64}$/.test(id);
}

/**
 * Parses a contact card from raw text or humoco://contact URI.
 * 
 * Handles:
 * 1. Embedded humoco://contact?did=...&name=...&sync=... inside multiline emails/chat messages
 * 2. Standalone DID string (did:key:...)
 */
export function parseContactCard(input: string): ParsedContactCard | null {
  if (!input || typeof input !== 'string') return null;

  const normalizedShare = normalizeShareLink(input);
  const effectiveInput =
    normalizedShare && normalizedShare.toLowerCase().startsWith('humoco://contact?')
      ? normalizedShare
      : input;
  const unwrapped = unwrapHumocoUriLines(effectiveInput, 'humoco://contact?');
  const match = unwrapped.match(CONTACT_URI_REGEX);
  if (match && match[1]) {
    try {
      const searchParams = new URLSearchParams(stripTrailingPunctuation(match[1]));
      const rawDid = searchParams.get('did');
      const did = rawDid ? canonicalizeUserIdCandidate(rawDid) : '';
      const name = searchParams.get('name')?.trim() || undefined;
      const rawSync = searchParams.getAll('sync');
      const syncUrls = rawSync
        .map(s => s.trim())
        .filter(s => s.length > 0 && hasAllowedSyncSchemeOrHost(s))
        .map(s => normalizeSyncUrlInput(s))
        .filter(Boolean)
        .slice(0, 3);

      const rawPs = searchParams.get('ps')?.trim();
      const rawPt = searchParams.get('pt')?.trim();
      const postSlotIdB64 = rawPs && POST_SLOT_ID_B64_RE.test(rawPs) ? rawPs : undefined;
      const postOpenTokenB64 = rawPt && POST_OPEN_TOKEN_B64_RE.test(rawPt) ? rawPt : undefined;

      if (did && isValidUserIdFormat(did)) {
        return {
          did,
          name,
          syncUrls: syncUrls.length > 0 ? syncUrls : undefined,
          postSlotIdB64,
          postOpenTokenB64,
        };
      }
    } catch {
      // Malformed humoco://contact URI fails closed below
    }
    return null;
  }

  // Normalize accidental line wraps mid-DID while rejecting legacy '@' prefixed IDs.
  const normalizedInput = normalizeCopiedText(input)
    .replace(/([a-z0-9:-])[ \t]*\r?\n[ \t]*@/gi, '$1@')
    .replace(/@[ \t]*\r?\n[ \t]*(?=did:key:)/gi, '@')
    .replace(/(did:key:z[1-9A-HJ-NP-Za-km-z]{6,})\r?\n[ \t]*([1-9A-HJ-NP-Za-km-z]{4,})/gi, '$1$2');
  const standalone = canonicalizeUserIdCandidate(normalizedInput);
  // Check if the trimmed/unwrapped input is a standalone bare DID
  if (standalone && !/\s/.test(standalone) && standalone.startsWith('did:')) {
    return isValidUserIdFormat(standalone) ? { did: standalone } : null;
  }

  // Extract embedded bare did:key:... ID from chat/email text; reject any '@did:key:' prefixed token.
  const trimmedNormalized = normalizedInput.trim();
  const embeddedDidMatch = trimmedNormalized.match(
    /(?:^|[\s"'`„“”‚‘’«»‹›<([])((?:[^\s"'`„“”‚‘’«»‹›<([\]]+@)?did:key:[a-zA-Z0-9]+)/i
  );
  if (embeddedDidMatch?.[1]) {
    const candidate = canonicalizeUserIdCandidate(embeddedDidMatch[1]);
    if (!candidate || candidate.includes('@')) return null;
    const tokenStart =
      (embeddedDidMatch.index ?? 0) + (embeddedDidMatch[0].length - embeddedDidMatch[1].length);
    const beforeToken = trimmedNormalized.slice(0, tokenStart);
    if (/@[ \t\r\n]*$/.test(beforeToken)) {
      return null;
    }
    return isValidUserIdFormat(candidate) ? { did: candidate } : null;
  }

  return null;
}

export const MAX_PAYMENT_NOTE_CHARS = 100;
export const MAX_PAYMENT_AMOUNT_CHARS = 64;
const MAX_CARD_URI_BASE64_CHARS = 256 * 1024;

function isDisallowedControlOrBidiCodePoint(code: number): boolean {
  return (
    code <= 0x08 ||
    (code >= 0x0b && code <= 0x1f) ||
    code === 0x7f ||
    (code >= 0x202a && code <= 0x202e) ||
    (code >= 0x2066 && code <= 0x2069)
  );
}

export function hasDisallowedControlOrBidi(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    if (isDisallowedControlOrBidiCodePoint(value.charCodeAt(i))) {
      return true;
    }
  }
  return false;
}

function stripDisallowedControlAndBidi(value?: string): string | undefined {
  if (!value) return undefined;
  let out = '';
  for (let i = 0; i < value.length; i += 1) {
    if (!isDisallowedControlOrBidiCodePoint(value.charCodeAt(i))) {
      out += value[i];
    }
  }
  const cleaned = out.trim();
  return cleaned || undefined;
}

/**
 * Validates and normalizes a positive payment amount string (no scientific notation,
 * NaN/Infinity, negative sign, or silent truncation). Returns `null` if invalid or `<= 0`.
 */
export function normalizePaymentAmount(raw: string | number | null | undefined): string | null {
  if (raw === undefined || raw === null) return null;
  const trimmed = String(raw).trim();
  if (!trimmed || trimmed.length > MAX_PAYMENT_AMOUNT_CHARS) return null;
  if (!NON_NEGATIVE_DECIMAL_RE.test(trimmed)) return null;
  const normalized = trimmed.replace(',', '.');
  if (!/[1-9]/.test(normalized)) return null;
  return normalized;
}

/**
 * Builds the compact humoco://pay URI for QR codes and links.
 */
export function buildPaymentRequestUri(params: PaymentRequestParams): string {
  const cleanTo = (params.to || '').trim();
  const cleanName = stripDisallowedControlAndBidi(params.name);
  const cleanUnit = stripDisallowedControlAndBidi(params.unit);
  const cleanStdUuid = stripDisallowedControlAndBidi(params.standardUuid);
  const cleanStdName = stripDisallowedControlAndBidi(params.standardName);
  const rawNote = stripDisallowedControlAndBidi(params.note);
  const cleanNote = rawNote ? Array.from(rawNote).slice(0, MAX_PAYMENT_NOTE_CHARS).join('').trim() : undefined;
  const hasCurrencySpec = Boolean(cleanStdUuid || cleanStdName || cleanUnit);
  const amountStr = hasCurrencySpec ? normalizePaymentAmount(params.amount) ?? undefined : undefined;

  const searchParams = new URLSearchParams();
  if (cleanTo) searchParams.set('to', cleanTo);
  if (cleanName) searchParams.set('name', cleanName);
  if (amountStr) searchParams.set('amount', amountStr);
  if (cleanUnit) searchParams.set('unit', cleanUnit);
  if (cleanStdUuid) searchParams.set('std', cleanStdUuid);
  if (cleanStdName) searchParams.set('stdName', cleanStdName);
  if (cleanNote) searchParams.set('note', cleanNote);
  if (params.isTest) searchParams.set('test', 'true');
  const validGeo = normalizeGeoList(params.geo);
  if (validGeo.length > 0) searchParams.set('geo', validGeo.join(','));
  if (params.postSlotIdB64 && POST_SLOT_ID_B64_RE.test(params.postSlotIdB64.trim())) {
    searchParams.set('ps', params.postSlotIdB64.trim());
  }
  if (params.postOpenTokenB64 && POST_OPEN_TOKEN_B64_RE.test(params.postOpenTokenB64.trim())) {
    searchParams.set('pt', params.postOpenTokenB64.trim());
  }
  searchParams.set('v', '1');

  return `humoco://pay?${searchParams.toString().replace(/\+/g, '%20').replace(/\(/g, '%28').replace(/\)/g, '%29')}`;
}

export function buildPaymentRequestText(params: PaymentRequestParams, t?: TFunction): string {
  const tr = (key: string, fallback: string) => (t ? t(key, { defaultValue: fallback }) : fallback);
  const cleanTo = (params.to || '').trim();
  const cleanName = stripDisallowedControlAndBidi(params.name);
  const cleanUnit = stripDisallowedControlAndBidi(params.unit);
  const cleanStdUuid = stripDisallowedControlAndBidi(params.standardUuid);
  const cleanStdName = stripDisallowedControlAndBidi(params.standardName);
  const cleanNote = stripDisallowedControlAndBidi(params.note);
  const hasCurrencySpec = Boolean(cleanStdUuid || cleanStdName || cleanUnit);
  const amountStr = hasCurrencySpec ? normalizePaymentAmount(params.amount) ?? undefined : undefined;

  const uri = buildPaymentRequestUri(params);
  const shareUri = wrapShareLink(uri) ?? uri;

  const heading = tr('transfer.paymentRequestText.heading', 'Human Money Zahlungsanforderung:');
  const recipientLabel = tr('transfer.paymentRequestText.recipient', 'Empfänger');
  const amountLabel = tr('transfer.paymentRequestText.amount', 'Betrag');
  const currencyLabel = tr('transfer.paymentRequestText.currency', 'Währung');
  const noteLabel = tr('transfer.paymentRequestText.note', 'Verwendungszweck');

  const lines: string[] = [heading];
  if (cleanName && cleanTo) {
    lines.push(`${recipientLabel}: ${cleanName} (${cleanTo})`);
  } else if (cleanName) {
    lines.push(`${recipientLabel}: ${cleanName}`);
  } else if (cleanTo) {
    lines.push(`${recipientLabel}: ${cleanTo}`);
  }

  if (amountStr && cleanUnit) {
    lines.push(`${amountLabel}: ${amountStr} ${cleanUnit}`);
  } else if (amountStr) {
    lines.push(`${amountLabel}: ${amountStr}`);
  } else if (cleanUnit) {
    lines.push(`${currencyLabel}: ${cleanUnit}`);
  }

  if (cleanNote) {
    lines.push(`${noteLabel}: ${cleanNote}`);
  }

  lines.push('');
  lines.push(shareUri);

  return lines.join('\n');
}

/**
 * Returns the requested major `v=` version number if the payment URI explicitly
 * specifies an unsupported future version (`> 1`), or `null` otherwise.
 */
export function getUnsupportedPaymentRequestVersion(input: string): number | null {
  if (!input || typeof input !== 'string') return null;

  const normalizedShare = normalizeShareLink(input);
  const effectiveInput =
    normalizedShare && normalizedShare.toLowerCase().startsWith('humoco://pay?')
      ? normalizedShare
      : input;
  const unwrapped = unwrapHumocoUriLines(effectiveInput, 'humoco://pay?');
  const match = unwrapped.match(PAY_URI_REGEX);
  if (!match || !match[1]) return null;

  try {
    const searchParams = new URLSearchParams(stripTrailingPunctuation(match[1]));
    const rawV = searchParams.get('v')?.trim();
    if (!rawV) return null;
    if (!/^\d+$/.test(rawV)) return null;
    const v = Number(rawV);
    return Number.isSafeInteger(v) && v > 1 ? v : null;
  } catch {
    return null;
  }
}

/**
 * Parses a payment request from arbitrary chat/email text.
 * 
 * Extracts humoco://pay?... and ensures 'to' starts with 'did:'.
 */
export function parsePaymentRequest(input: string): ParsedPaymentRequest | null {
  if (!input || typeof input !== 'string') return null;

  const normalizedShare = normalizeShareLink(input);
  const effectiveInput =
    normalizedShare && normalizedShare.toLowerCase().startsWith('humoco://pay?')
      ? normalizedShare
      : input;
  const unwrapped = unwrapHumocoUriLines(effectiveInput, 'humoco://pay?');
  const match = unwrapped.match(PAY_URI_REGEX);
  if (!match || !match[1]) return null;

  try {
    const searchParams = new URLSearchParams(stripTrailingPunctuation(match[1]));
    const rawV = searchParams.get('v')?.trim();
    if (rawV !== undefined) {
      if (!/^\d+$/.test(rawV)) return null;
      const v = Number(rawV);
      if (!Number.isSafeInteger(v) || v !== 1) {
        return null;
      }
    }
    const rawTo = searchParams.get('to');
    const to = rawTo ? canonicalizeUserIdCandidate(rawTo) : '';

    if (!to || !isValidUserIdFormat(to)) {
      return null;
    }

    const name = searchParams.get('name')?.trim() || undefined;
    const standardUuid = searchParams.get('std')?.trim() || undefined;
    const standardName = searchParams.get('stdName')?.trim() || undefined;
    const unit = searchParams.get('unit')?.trim() || undefined;
    const rawAmount = searchParams.get('amount')?.trim();
    let amount: string | undefined;
    if (rawAmount) {
      const normalizedAmount = normalizePaymentAmount(rawAmount);
      if (normalizedAmount === null) {
        return null;
      }
      amount = normalizedAmount;
    }
    const note = searchParams.get('note')?.trim() || undefined;
    for (const field of [name, standardUuid, standardName, unit, note]) {
      if (field && hasDisallowedControlOrBidi(field)) {
        return null;
      }
    }

    const testParam = searchParams.get('test');
    const isTest = testParam !== null ? (testParam === 'true' || testParam === '1') : undefined;
    const rawGeoParam = searchParams.get('geo');
    const parsedGeo = rawGeoParam
      ? normalizeGeoList(rawGeoParam.split(','))
      : [];
    const geo = parsedGeo.length > 0 ? parsedGeo : undefined;
    const rawPs = searchParams.get('ps')?.trim();
    const rawPt = searchParams.get('pt')?.trim();
    const postSlotIdB64 = rawPs && POST_SLOT_ID_B64_RE.test(rawPs) ? rawPs : undefined;
    const postOpenTokenB64 = rawPt && POST_OPEN_TOKEN_B64_RE.test(rawPt) ? rawPt : undefined;

    return {
      to,
      name,
      standardUuid,
      standardName,
      unit,
      amount,
      note,
      isTest,
      geo,
      postSlotIdB64,
      postOpenTokenB64,
    };
  } catch {
    return null;
  }
}

/**
 * Decodes a 32-byte URL-safe base64 string (e.g. `ps` parameter in `humoco://contact`)
 * to its canonical 64-character lowercase hexadecimal representation.
 */
export function base64UrlToHex64(rawBase64?: string | null): string | undefined {
  const clean = rawBase64?.trim();
  if (!clean || !POST_SLOT_ID_B64_RE.test(clean)) {
    return undefined;
  }
  try {
    const b64 = clean.replace(/-/g, '+').replace(/_/g, '/');
    const padLen = (4 - (b64.length % 4)) % 4;
    const binStr = typeof globalThis.atob === 'function' ? globalThis.atob(b64 + '='.repeat(padLen)) : '';
    if (binStr.length !== 32) {
      return undefined;
    }
    let hex = '';
    for (let i = 0; i < 32; i++) {
      hex += binStr.charCodeAt(i).toString(16).padStart(2, '0');
    }
    return isValidSlotHex64(hex) ? hex : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Builds up to 3 normalized contact sync descriptors from `humoco://contact` URI fields,
 * attaching the decoded 64-hex `postSlotIdB64` exclusively to the primary endpoint (index 0).
 */
export function buildContactSyncDescriptors(
  syncUrls?: string[],
  postSlotIdB64?: string,
): FrontendSyncDescriptor[] {
  const slotId = base64UrlToHex64(postSlotIdB64);
  const out: FrontendSyncDescriptor[] = [];
  for (const rawUrl of syncUrls ?? []) {
    if (out.length >= 3) break;
    const normalized = normalizeSyncUrlInput(rawUrl);
    if (!normalized) continue;
    const key = normalized.toLowerCase();
    if (out.some((d) => d.writeUrl.toLowerCase() === key)) continue;
    out.push({
      writeUrl: normalized,
      readUrl: '',
      dropPub: '',
      failCount: 0,
      status: 'unverified',
      ...(out.length === 0 && slotId ? { slotId } : {}),
    });
  }
  return out;
}

/**
 * Merges incoming sync descriptors into an existing contact sync list (capped at 3),
 * deduplicating by normalized write/read URL and backfilling missing valid `slotId`s.
 */
export function mergeContactSyncDescriptors(
  existing: FrontendSyncDescriptor[],
  incoming: FrontendSyncDescriptor[],
  maxCount = 3,
): { merged: FrontendSyncDescriptor[]; addedCount: number } {
  const merged = [...existing].slice(0, maxCount);
  let addedCount = 0;
  for (const candidate of incoming) {
    const normWrite = (normalizeSyncUrlInput(candidate.writeUrl) || candidate.writeUrl).trim();
    const normRead = (normalizeSyncUrlInput(candidate.readUrl) || candidate.readUrl).trim();
    const candidateKey = (normWrite || normRead).toLowerCase();
    if (!candidateKey) continue;
    const duplicateIndex = merged.findIndex((d) => {
      const existingWrite = (normalizeSyncUrlInput(d.writeUrl) || d.writeUrl).toLowerCase();
      const existingRead = (normalizeSyncUrlInput(d.readUrl) || d.readUrl).toLowerCase();
      return existingWrite === candidateKey || existingRead === candidateKey;
    });
    if (duplicateIndex >= 0) {
      const existingEntry = merged[duplicateIndex];
      if (!isValidSlotHex64(existingEntry.slotId) && isValidSlotHex64(candidate.slotId)) {
        merged[duplicateIndex] = {
          ...existingEntry,
          slotId: candidate.slotId,
        };
        addedCount += 1;
      }
    } else if (merged.length < maxCount) {
      merged.push({
        ...candidate,
        writeUrl: normWrite || candidate.writeUrl,
        readUrl: normRead || candidate.readUrl,
      });
      addedCount += 1;
    }
  }
  return { merged, addedCount };
}

/**
 * Extracts a supported deep link (`https://hmon.me/<6-types>#...` or `humoco://...`)
 * from raw dropped/pasted text and normalizes it to canonical `humoco://...`.
 */
export function extractHumocoDeepLink(rawText?: string | null): string | null {
  const normalized = normalizeShareLink(rawText);
  if (normalized) return normalized;
  if (!rawText || typeof rawText !== 'string') return null;
  const trimmed = normalizeCopiedText(rawText).trim();
  if (!trimmed) return null;
  const match = trimmed.match(DEEPLINK_PATTERN);
  if (match?.[1]) {
    return stripTrailingPunctuation(match[1]);
  }
  return null;
}

/**
 * Extracts a `humoco://peer?...` direct Wi-Fi pairing URI from arbitrary text, or returns null.
 */
export function extractPeerUri(rawText?: string | null): string | null {
  const found = extractHumocoDeepLink(rawText);
  return found && /^humoco:\/\/peer\?/i.test(found) ? found : null;
}

/**
 * Parses a humoco://card URI from arbitrary text.
 *
 * Extracts direct humoco://card?c=<card_wire>[&h=<hops>] (SD-JWT wire format).
 */
export function parseCardUri(input: string): ParsedCardUri | null {
  if (!input || typeof input !== 'string') return null;

  const unwrapped = unwrapHumocoUriLines(input, 'humoco://card?');
  const match = unwrapped.match(CARD_URI_REGEX);
  if (!match || !match[1]) return null;

  try {
    // Strip trailing sentence punctuation without ever stripping '~' (SD-JWT separator).
    const searchParams = new URLSearchParams(stripTrailingPunctuation(match[1]));
    const cardWire = searchParams.get('c')?.trim();
    if (
      !cardWire ||
      cardWire.length > MAX_CARD_URI_BASE64_CHARS ||
      !/^[A-Za-z0-9\-_.~]+$/.test(cardWire)
    ) {
      return null;
    }

    const hopsRaw = searchParams.get('h')?.trim();
    let hops = 1;
    if (hopsRaw !== undefined && hopsRaw !== '') {
      if (!/^\d+$/.test(hopsRaw)) return null;
      const parsedHops = Number.parseInt(hopsRaw, 10);
      if (!Number.isFinite(parsedHops) || parsedHops < 1 || parsedHops > 255) return null;
      hops = parsedHops;
    }

    return {
      cardWire,
      hops,
      envelopeJson: JSON.stringify({ card_wire: cardWire, hops }),
    };
  } catch {
    return null;
  }
}

/**
 * Extracts a canonical CardEnvelope payload string (`humoco://card?c=...` or JSON envelope)
 * from raw text, email messages, or file contents.
 */
export function extractCardPayload(raw: string): string | null {
  if (!raw || typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;

  const parsedCard = parseCardUri(trimmed);
  if (parsedCard?.cardWire) {
    return parsedCard.hops === 1
      ? `humoco://card?c=${parsedCard.cardWire}`
      : `humoco://card?c=${parsedCard.cardWire}&h=${parsedCard.hops}`;
  }

  const firstBrace = trimmed.indexOf('{');
  const lastBrace = trimmed.lastIndexOf('}');
  if (firstBrace !== -1 && lastBrace > firstBrace) {
    const candidate = trimmed.slice(firstBrace, lastBrace + 1);
    try {
      const parsed = JSON.parse(candidate) as Record<string, unknown> | null;
      if (
        typeof parsed === 'object' &&
        parsed !== null &&
        Object.prototype.hasOwnProperty.call(parsed, 'card_wire') &&
        typeof parsed.card_wire === 'string' &&
        parsed.card_wire.trim().length > 0
      ) {
        return candidate;
      }
    } catch {
      return null;
    }
  }
  return null;
}

/**
 * Central input normalizer/parser for Human Money URIs (`humoco://pay`, `humoco://card`,
 * `humoco://contact`), raw JSON CardEnvelopes, and standalone or chat-embedded User IDs.
 */
export function parseHumocoInput(raw: string): ParsedHumocoInput | null {
  if (!raw || typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;

  const payment = parsePaymentRequest(trimmed);
  if (payment) {
    const deepLink = extractHumocoDeepLink(trimmed) || buildPaymentRequestUri(payment);
    return { kind: 'payment', payment, uri: deepLink };
  }
  if (PAY_URI_REGEX.test(unwrapHumocoUriLines(trimmed, 'humoco://pay?'))) {
    return null;
  }

  const parsedCardUri = parseCardUri(trimmed);
  if (parsedCardUri) {
    const payload =
      parsedCardUri.hops === 1
        ? `humoco://card?c=${parsedCardUri.cardWire}`
        : `humoco://card?c=${parsedCardUri.cardWire}&h=${parsedCardUri.hops}`;
    return { kind: 'card', card: parsedCardUri, payload };
  }

  const parsedSyncUri = parseSyncUri(trimmed);
  if (parsedSyncUri) {
    return { kind: 'sync', sync: parsedSyncUri };
  }

  const parsedCellUri = parseCellUri(trimmed);
  if (parsedCellUri) {
    return { kind: 'cell', cell: parsedCellUri };
  }

  const cardJsonPayload = extractCardPayload(trimmed);
  if (cardJsonPayload && cardJsonPayload.startsWith('{')) {
    let parsedWire = '';
    let parsedHops = 1;
    try {
      const obj = JSON.parse(cardJsonPayload) as { card_wire?: unknown; hops?: unknown };
      if (typeof obj.card_wire === 'string') parsedWire = obj.card_wire;
      if (typeof obj.hops === 'number' && Number.isInteger(obj.hops) && obj.hops >= 1) {
        parsedHops = obj.hops;
      }
    } catch {
      // keep defaults
    }
    return {
      kind: 'card',
      card: { cardWire: parsedWire, hops: parsedHops, envelopeJson: cardJsonPayload },
      payload: cardJsonPayload,
    };
  }

  const contact = parseContactCard(trimmed);
  if (contact) {
    const normalizedContact = normalizeShareLink(trimmed);
    const hasContactUri =
      Boolean(normalizedContact?.toLowerCase().startsWith('humoco://contact?')) ||
      CONTACT_URI_REGEX.test(unwrapHumocoUriLines(trimmed, 'humoco://contact?'));
    if (hasContactUri) {
      return { kind: 'contact', contact };
    }
    return { kind: 'did', did: contact.did };
  }

  return null;
}

/**
 * Extracts and validates a canonical User ID (`did:key:z...`)
 * from URIs, contact links, or chat/email paste.
 * Signed card envelopes require canonical Ed25519 verification via `marketService.resolveCardRecipient`.
 */
export function normalizeUserIdInput(raw: string): string | null {
  const parsed = parseHumocoInput(raw);
  if (!parsed) return null;
  switch (parsed.kind) {
    case 'payment':
      return parsed.payment.to;
    case 'contact':
      return parsed.contact.did;
    case 'card':
      return null;
    case 'sync':
      return null;
    case 'cell':
      return null;
    case 'did':
      return parsed.did;
  }
}

/**
 * Builds a shareable `humoco://sync?url=...` deep-link using the short sync URL
 * (without redundant `/sync.php`) or preserves `.json` sync list URLs intact.
 */
export function buildSyncShareUri(rawUrl: string): string {
  const normalized = normalizeSyncUrlInput(rawUrl);
  if (!normalized) return '';
  const compact = formatShortSyncUrl(normalized);
  return `humoco://sync?url=${encodeURIComponent(compact)}`;
}

function hasControlOrWhitespace(value: string): boolean {
  if (/\s/.test(value)) return true;
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) return true;
  }
  return false;
}

/**
 * Parses a `humoco://sync?url=...` deep-link from pasted/scanned text and safely normalizes
 * the embedded server or `.json` list URL without appending `/sync.php` to `.json` lists.
 */
export function parseSyncUri(input: string): ParsedSyncUri | null {
  if (!input || typeof input !== 'string') return null;

  const normalizedShare = normalizeShareLink(input);
  const effectiveInput =
    normalizedShare && normalizedShare.toLowerCase().startsWith('humoco://sync?')
      ? normalizedShare
      : input;
  const unwrapped = unwrapHumocoUriLines(effectiveInput, 'humoco://sync?');
  const match = unwrapped.match(SYNC_URI_REGEX);
  if (!match || !match[1]) return null;

  try {
    const searchParams = new URLSearchParams(stripTrailingPunctuation(match[1]));
    const rawTarget = searchParams.get('url')?.trim();
    if (!rawTarget || hasControlOrWhitespace(rawTarget)) return null;
    const normalized = normalizeSyncUrlInput(rawTarget);
    if (!normalized) return null;
    return {
      url: normalized,
      isList: isSyncListJsonUrl(normalized),
    };
  } catch {
    return null;
  }
}

function normalizeCellBootstrapUrl(raw: string): string | null {
  const trimmed = raw.trim().replace(/\/+$/, '');
  if (!trimmed || trimmed.length > 512 || hasControlOrWhitespace(trimmed)) return null;
  try {
    const u = new URL(trimmed);
    if (u.username || u.password) return null;
    if (u.protocol === 'https:') {
      return trimmed;
    }
    if (
      u.protocol === 'http:' &&
      (u.hostname === '127.0.0.1' || u.hostname === 'localhost' || u.hostname === '[::1]')
    ) {
      return trimmed;
    }
    return null;
  } catch {
    return null;
  }
}

export function buildCellUri(params: ParsedCellUri): string {
  const qs = new URLSearchParams();
  qs.set('net', params.networkId.trim().toLowerCase());
  qs.set('url', params.bootstrapUrl.trim().replace(/\/+$/, ''));
  if (params.claimCode?.trim()) {
    qs.set('claim', params.claimCode.trim());
  }
  if (typeof params.preferredServerId === 'number' && params.preferredServerId >= 1) {
    qs.set('server', String(Math.floor(params.preferredServerId)));
  }
  if (params.cellNameHint?.trim()) {
    qs.set('name', params.cellNameHint.trim());
  }
  return `humoco://cell?${qs.toString()}`;
}

export function parseCellUri(input: string): ParsedCellUri | null {
  if (!input || typeof input !== 'string') return null;
  const normalizedShare = normalizeShareLink(input);
  const effectiveInput =
    normalizedShare && normalizedShare.toLowerCase().startsWith('humoco://cell?')
      ? normalizedShare
      : input;
  const unwrapped = unwrapHumocoUriLines(effectiveInput, 'humoco://cell?');
  const match = unwrapped.match(CELL_URI_REGEX);
  if (!match || !match[1]) return null;

  try {
    const searchParams = new URLSearchParams(stripTrailingPunctuation(match[1]));
    const rawNet = (searchParams.get('net') || searchParams.get('network_id') || '').trim().toLowerCase();
    if (!/^[0-9a-f]{64}$/.test(rawNet)) return null;
    const rawUrl = searchParams.get('url')?.trim() ?? '';
    const bootstrapUrl = normalizeCellBootstrapUrl(rawUrl);
    if (!bootstrapUrl) return null;
    const claimCode = searchParams.get('claim')?.trim() || undefined;
    const cellNameHint = searchParams.get('name')?.trim() || undefined;
    const serverRaw = searchParams.get('server')?.trim();
    let preferredServerId: number | undefined;
    if (serverRaw && /^\d+$/.test(serverRaw)) {
      const parsedNum = Number.parseInt(serverRaw, 10);
      if (parsedNum >= 1 && parsedNum <= 65535) {
        preferredServerId = parsedNum;
      }
    }
    return {
      networkId: rawNet,
      bootstrapUrl,
      ...(claimCode ? { claimCode } : {}),
      ...(preferredServerId !== undefined ? { preferredServerId } : {}),
      ...(cellNameHint ? { cellNameHint } : {}),
    };
  } catch {
    return null;
  }
}

/**
 * Normalizes user-entered or pasted Sync Service URLs (extracts embedded http/https URLs from chat text,
 * enforces https except loopback, strips query/fragment, appends `/sync.php` cleanly unless `.json` list).
 */
export function normalizeSyncUrlInput(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return '';

  const parsedDeepLink = parseSyncUri(trimmed);
  if (parsedDeepLink) {
    return parsedDeepLink.url;
  }

  const embeddedUrl = trimmed.match(/https?:\/\/[^\s<>"'`„“”‚‘’«»‹›]+/i);
  let s = embeddedUrl ? embeddedUrl[0].replace(/[.,;:!?)\]"'`„“”‚‘’«»‹›]+$/, '') : trimmed;
  if (!hasAllowedSyncSchemeOrHost(s)) {
    return '';
  }

  if (!s.includes('://')) {
    s = 'https://' + s;
  } else if (s.toLowerCase().startsWith('http://')) {
    const after = s.slice(7);
    const ipv6Match = after.match(/^(\[[^\]]+\])/);
    const host = (ipv6Match ? ipv6Match[1] : after.split(/[/:]/)[0]).toLowerCase();
    if (host !== 'localhost' && host !== '127.0.0.1' && host !== '[::1]') {
      s = 'https://' + after;
    }
  } else if (!s.toLowerCase().startsWith('https://')) {
    return '';
  }

  s = s.replace(/[#?].*$/, '');

  const schemeIdx = s.indexOf('://');
  const scheme = s.substring(0, schemeIdx + 3).toLowerCase();
  const rest = s.substring(schemeIdx + 3);

  const firstSlash = rest.indexOf('/');
  let authority = firstSlash === -1 ? rest : rest.substring(0, firstSlash);
  const rawPath = firstSlash === -1 ? '/' : rest.substring(firstSlash);

  authority = authority.toLowerCase();

  if (scheme === 'https://' && authority.endsWith(':443')) {
    authority = authority.slice(0, -4);
  } else if (scheme === 'http://' && authority.endsWith(':80')) {
    authority = authority.slice(0, -3);
  }

  const cleanPath = rawPath
    .replace(/\/+$/, '')
    .replace(/\/d-[0-9a-fA-F]{16}$/, '');
  const isJsonList = /\.json$/i.test(cleanPath);
  let canonicalPath: string;
  if (!cleanPath || cleanPath === '') {
    canonicalPath = '/sync.php';
  } else if (isJsonList || cleanPath.endsWith('/sync.php') || cleanPath === '/sync.php') {
    canonicalPath = cleanPath;
  } else {
    canonicalPath = `${cleanPath}/sync.php`;
  }

  const normalized = `${scheme}${authority}${canonicalPath}`;
  try {
    const parsed = new URL(normalized);
    if (
      (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') ||
      !parsed.hostname ||
      parsed.username ||
      parsed.password
    ) {
      return '';
    }
  } catch {
    return '';
  }

  return normalized;
}

