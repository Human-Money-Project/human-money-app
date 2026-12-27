import { describe, it, expect } from 'vitest';
import { Buffer } from 'node:buffer';
import type { TFunction } from 'i18next';
import {
  buildContactUri,
  buildContactSyncDescriptors,
  parseContactCard,
  buildPaymentRequestUri,
  buildPaymentRequestText,
  extractHumocoDeepLink,
  getUnsupportedPaymentRequestVersion,
  parsePaymentRequest,
  parseCardUri,
  parseHumocoInput,
  normalizeUserIdInput,
  normalizeSyncUrlInput,
  buildSyncShareUri,
  parseSyncUri,
  buildCellUri,
  parseCellUri,
  extractCardPayload,
  extractPeerUri,
  isValidUserIdFormat,
  normalizeShareLink,
} from '../humocoUri';
import { formatDisplaySyncUrl, formatShortSyncUrl, isSyncListJsonUrl } from '../syncUrl';

describe('humocoUri Utilities', () => {
  const sampleDid = 'did:key:z6MkuT52y5aBqB9R5e6v18c8P4h5M8Z7v';
  const sampleSai = 'alice:work@did:key:z6MkuT52y5aBqB9R5e6v18c8P4h5M8Z7v';

  describe('buildContactUri', () => {
    it('outputs a compact humoco://contact URI encoding parentheses safely', () => {
      const text = buildContactUri({
        did: sampleDid,
        name: 'Alice (Workshop)',
        syncUrls: ['https://sync1.example.org/sync.php', 'https://sync2.example.org/sync.php'],
      });
      expect(text).not.toContain('\n');
      expect(text).not.toContain('(');
      expect(text).not.toContain(')');
      expect(text).toBe(
        `humoco://contact?did=${encodeURIComponent(sampleDid)}&name=Alice%20%28Workshop%29&sync=sync1.example.org&sync=sync2.example.org`
      );
    });

    it('outputs a compact humoco://contact URI without name', () => {
      const text = buildContactUri({ did: sampleDid });
      expect(text).toBe(`humoco://contact?did=${encodeURIComponent(sampleDid)}`);
    });
  });

  describe('parseContactCard', () => {
    it('parses humoco://contact embedded in multiline text with sync parameters', () => {
      const email = `
        Hallo Basti!
        Hier ist meine Kontaktkarte für Human Money:
        
        humoco://contact?did=${encodeURIComponent(sampleDid)}&name=${encodeURIComponent('Dr. René Schäfer')}&sync=${encodeURIComponent('https://node1.humoco.org/sync.php')}&sync=${encodeURIComponent('https://node2.humoco.org/sync.php')}
        
        Bitte füge mich hinzu!
        Viele Grüße, René
      `;

      const result = parseContactCard(email);
      expect(result).not.toBeNull();
      expect(result?.did).toBe(sampleDid);
      expect(result?.name).toBe('Dr. René Schäfer');
      expect(result?.syncUrls).toEqual([
        'https://node1.humoco.org/sync.php',
        'https://node2.humoco.org/sync.php',
      ]);
    });

    it('parses humoco://contact without name and without sync', () => {
      const raw = `Check this: humoco://contact?did=${encodeURIComponent(sampleDid)}`;
      const result = parseContactCard(raw);
      expect(result).toEqual({ did: sampleDid, name: undefined, syncUrls: undefined });
    });

    it('limits parsed sync URLs to maximum 3 and filters non-http(s)', () => {
      const raw = `humoco://contact?did=${encodeURIComponent(sampleDid)}&sync=ftp://bad.com&sync=sync1.org&sync=http://127.0.0.1:8080&sync=sync3.org&sync=sync4.org`;
      const result = parseContactCard(raw);
      expect(result?.syncUrls).toEqual([
        'https://sync1.org/sync.php',
        'http://127.0.0.1:8080/sync.php',
        'https://sync3.org/sync.php',
      ]);

      const uri = buildContactUri({
        did: sampleDid,
        syncUrls: [
          'https://s1.example/sync.php',
          'https://s2.example/sync.php',
          'https://s3.example/sync.php',
          'https://s4.example/sync.php',
        ],
      });
      expect(parseContactCard(uri)?.syncUrls).toEqual([
        'https://s1.example/sync.php',
        'https://s2.example/sync.php',
        'https://s3.example/sync.php',
      ]);
    });

    it('parses standalone and embedded bare did:key strings and strictly rejects legacy @-prefixed IDs', () => {
      expect(parseContactCard(`   \n  ${sampleDid}  \t `)).toEqual({ did: sampleDid });
      expect(parseContactCard(`Hi! Here is my ID:\n"${sampleDid}"\nSee you tomorrow!`)).toEqual({
        did: sampleDid,
      });
      expect(parseContactCard(`"${sampleDid}"`)).toEqual({ did: sampleDid });
      expect(parseContactCard(` ${sampleSai} `)).toBeNull();
      expect(parseContactCard(`My work account is ${sampleSai} thanks!`)).toBeNull();
      expect(parseContactCard(`"kasse:7x9@${sampleDid}"`)).toBeNull();
      expect(parseContactCard(`Bitte zahle an \`kasse:7x9@${sampleDid}\``)).toBeNull();
      expect(parseContactCard(`Bitte zahle an kasse@${sampleDid}`)).toBeNull();
      expect(parseContactCard(`kasse:7x9@\n${sampleDid}`)).toBeNull();
      expect(parseContactCard(`humoco://contact?did=${encodeURIComponent(sampleSai)}&name=Bob`)).toBeNull();
    });

    it('returns null for arbitrary text or invalid did', () => {
      expect(parseContactCard('')).toBeNull();
      expect(parseContactCard('random chatter without any did')).toBeNull();
      expect(parseContactCard('humoco://contact?did=not-a-did')).toBeNull();
      expect(parseContactCard('https://example.com/not-did')).toBeNull();
    });
  });

  describe('buildPaymentRequestText', () => {
    it('builds a complete payment request with all fields', () => {
      const text = buildPaymentRequestText({
        to: sampleDid,
        name: 'Biogarten Imkerei',
        standardUuid: 'std-minuto-001',
        standardName: 'Minuto',
        unit: 'Minuten',
        amount: '15.5',
        note: '2 Gläser Honig & Propolis',
        isTest: true,
      });

      expect(text).toContain('Human Money Zahlungsanforderung:');
      expect(text).toContain(`Empfänger: Biogarten Imkerei (${sampleDid})`);
      expect(text).toContain('Betrag: 15.5 Minuten');
      expect(text).toContain('Verwendungszweck: 2 Gläser Honig & Propolis');
      expect(text).toContain('https://hmon.me/pay#');
      const canonical = normalizeShareLink(text);
      expect(canonical).not.toBeNull();
      expect(canonical!).toContain('humoco://pay?');
      expect(canonical!).toContain(`to=${encodeURIComponent(sampleDid)}`);
      expect(canonical!).toContain(`name=${encodeURIComponent('Biogarten Imkerei')}`);
      expect(canonical!).toContain('amount=15.5');
      expect(canonical!).toContain('unit=Minuten');
      expect(canonical!).toContain('std=std-minuto-001');
      expect(canonical!).toContain('stdName=Minuto');
      expect(canonical!).toContain(`note=${encodeURIComponent('2 Gläser Honig & Propolis')}`);
      expect(canonical!).toContain('test=true');
    });

    it('builds a minimal payment request', () => {
      const text = buildPaymentRequestText({
        to: sampleDid,
      });

      expect(text).toContain('Human Money Zahlungsanforderung:');
      expect(text).toContain(`Empfänger: ${sampleDid}`);
      expect(text).not.toContain('Betrag:');
      expect(text).not.toContain('Verwendungszweck:');
      expect(text).toContain('https://hmon.me/pay#');
      expect(normalizeShareLink(text)).toBe(`humoco://pay?to=${encodeURIComponent(sampleDid)}&v=1`);
    });
  });

  describe('parsePaymentRequest', () => {
    it('extracts payment request from multiline chat message with umlauts', () => {
      const chatMessage = `
        Hi Alice,
        bitte überweise mir die 15 Minuto für den Honig:
        humoco://pay?to=${encodeURIComponent(sampleDid)}&name=${encodeURIComponent('Bob Imker')}&amount=15&unit=Minuto&std=minuto-uuid&note=${encodeURIComponent('2 Gläser Sommerblüte')}&test=true
        Danke dir!
      `;

      const result = parsePaymentRequest(chatMessage);
      expect(result).not.toBeNull();
      expect(result?.to).toBe(sampleDid);
      expect(result?.name).toBe('Bob Imker');
      expect(result?.amount).toBe('15');
      expect(result?.unit).toBe('Minuto');
      expect(result?.standardUuid).toBe('minuto-uuid');
      expect(result?.note).toBe('2 Gläser Sommerblüte');
      expect(result?.isTest).toBe(true);
    });

    it('ignores non-canonical legacy parameter names standardUuid and notes under zero-compat', () => {
      const raw = `humoco://pay?to=${encodeURIComponent(sampleDid)}&standardUuid=custom-std&notes=Miete%20Werkstatt&isTest=true`;
      const result = parsePaymentRequest(raw);
      expect(result).toEqual({
        to: sampleDid,
        name: undefined,
        standardUuid: undefined,
        standardName: undefined,
        unit: undefined,
        amount: undefined,
        note: undefined,
        isTest: undefined,
        geo: undefined,
      });
    });

    it('emits &geo= only when valid canonical circles exist and filters invalid/legacy/excess entries on parse', () => {
      const uriWithGeo = buildPaymentRequestUri({
        to: sampleDid,
        amount: '10',
        unit: 'Minuto',
        geo: ['51.11:10.93:5', 'u33dc', '51.11:10.93:5', '52.52:13.4:20', '48.14:11.58:80', '50.11:8.68:300'],
      });
      expect(uriWithGeo).toContain('&geo=51.11%3A10.93%3A5%2C52.52%3A13.4%3A20%2C48.14%3A11.58%3A80');
      expect(uriWithGeo).not.toContain('u33dc');

      const parsed = parsePaymentRequest(uriWithGeo);
      expect(parsed?.geo).toEqual(['51.11:10.93:5', '52.52:13.4:20', '48.14:11.58:80']);

      const uriNoGeo = buildPaymentRequestUri({
        to: sampleDid,
        amount: '10',
        unit: 'Minuto',
        geo: [],
      });
      expect(uriNoGeo).not.toContain('geo=');
      expect(parsePaymentRequest(`humoco://pay?to=${encodeURIComponent(sampleDid)}&geo=bad!,u0t8`)?.geo).toBeUndefined();
    });

    it('returns null if to is missing or not a did', () => {
      expect(parsePaymentRequest('humoco://pay?amount=50')).toBeNull();
      expect(parsePaymentRequest('humoco://pay?to=invalid-recipient&amount=50')).toBeNull();
      expect(parsePaymentRequest('Just text without uri')).toBeNull();
    });

    it('rejects unsupported future v= versions and v=0 while preserving v=1 and omitted v', () => {
      const v2Uri = `humoco://pay?to=${encodeURIComponent(sampleDid)}&amount=10&unit=Minuto&v=2`;
      expect(getUnsupportedPaymentRequestVersion(v2Uri)).toBe(2);
      expect(parsePaymentRequest(v2Uri)).toBeNull();

      const v0Uri = `humoco://pay?to=${encodeURIComponent(sampleDid)}&amount=10&unit=Minuto&v=0`;
      expect(getUnsupportedPaymentRequestVersion(v0Uri)).toBeNull();
      expect(parsePaymentRequest(v0Uri)).toBeNull();

      const v1Uri = `humoco://pay?to=${encodeURIComponent(sampleDid)}&amount=10&unit=Minuto&v=1`;
      expect(getUnsupportedPaymentRequestVersion(v1Uri)).toBeNull();
      expect(parsePaymentRequest(v1Uri)?.amount).toBe('10');
    });
  });

  describe('parseCardUri', () => {
    const sampleCardWire = 'eyJhbGciOiJFZERTQSIsInR5cCI6Imh1bW9jby1jYXJkK3NkLWp3dCJ9.payload.sig~WyJzYWx0IiwyLHsiayI6Im5hbWUifV0~';
    const sampleEnvelopeJson = JSON.stringify({
      card_wire: sampleCardWire,
      hops: 1,
    });

    it('parses a humoco://card URI and preserves SD-JWT wire + optional hops', () => {
      const uri = `humoco://card?c=${sampleCardWire}`;
      const result = parseCardUri(uri);
      expect(result).not.toBeNull();
      expect(result?.cardWire).toBe(sampleCardWire);
      expect(result?.hops).toBe(1);
      expect(result?.envelopeJson).toBe(sampleEnvelopeJson);

      const forwarded = parseCardUri(`humoco://card?c=${sampleCardWire}&h=3`);
      expect(forwarded?.hops).toBe(3);
      expect(parseCardUri(`humoco://card?c=${sampleCardWire}&h=0`)).toBeNull();
    });

    it('unwraps line-wrapped humoco:// URIs from email clients', () => {
      const fullUri = `humoco://contact?did=${encodeURIComponent(sampleDid)}&name=Alice%20%28Shop%29`;
      const wrapped = `${fullUri.slice(0, 32)}\n${fullUri.slice(32, 58)}\n  ${fullUri.slice(58)}`;
      const result = parseContactCard(wrapped);
      expect(result).toEqual({
        did: sampleDid,
        name: 'Alice (Shop)',
        syncUrls: undefined,
      });
    });

    it('parses humoco://card embedded in chat or email text (including wrapped ~ continuation lines)', () => {
      const [jws, disc] = sampleCardWire.split('~');
      const message = `
        Hey check out my contact card:
        humoco://card?c=${jws}~
        ${disc}~
        See you on the marketplace!
      `;
      const result = parseCardUri(message);
      expect(result).not.toBeNull();
      expect(result?.cardWire).toBe(sampleCardWire);
      expect(result?.hops).toBe(1);
    });

    it('returns null for empty or invalid card URI', () => {
      expect(parseCardUri('')).toBeNull();
      expect(parseCardUri('humoco://card')).toBeNull();
      expect(parseCardUri('humoco://card?other=param')).toBeNull();
      expect(parseCardUri('https://example.com/card?c=hdr.payload.sig')).toBeNull();
      expect(parseCardUri('humoco://card?env=eyJ0ZXN0IjoxfQ')).toBeNull();
    });

    it('handles trailing punctuation, case-insensitive schemes, and German comma decimals in chat paste', () => {
      const contactRes = parseContactCard(`Bitte nimm (HUMOCO://CONTACT?did=${encodeURIComponent(sampleDid)}).`);
      expect(contactRes?.did).toBe(sampleDid);

      const payRes = parsePaymentRequest(
        `Überweise bitte an HUMOCO://PAY?to=${encodeURIComponent(sampleDid)}&amount=15,50.`
      );
      expect(payRes?.to).toBe(sampleDid);
      expect(payRes?.amount).toBe('15.50');

      const cardRes = parseCardUri(`Meine Karte: humoco://card?c=${sampleCardWire}!`);
      expect(cardRes?.cardWire).toBe(sampleCardWire);
    });

    it('does not append trailing prose greetings like Danke! to multiline humoco URIs', () => {
      const chatText = [
        `humoco://pay?to=${encodeURIComponent(sampleDid)}&amount=25`,
        'Danke!',
      ].join('\n');
      const parsed = parsePaymentRequest(chatText);
      expect(parsed?.to).toBe(sampleDid);
      expect(parsed?.amount).toBe('25');

      const cardText = [
        `humoco://card?c=${sampleCardWire}`,
        'Danke!',
      ].join('\n');
      const parsedCard = parseCardUri(cardText);
      expect(parsedCard?.cardWire).toBe(sampleCardWire);
    });
  });

  describe('centralized normalizer & validators', () => {
    const toBase64Url = (obj: unknown) =>
      Buffer.from(JSON.stringify(obj), 'utf8')
        .toString('base64')
        .replace(/\+/g, '-')
        .replace(/\//g, '_')
        .replace(/=+$/, '');

    it('isValidUserIdFormat accepts bare did:key DIDs and rejects prefixed or malformed inputs', () => {
      expect(isValidUserIdFormat(sampleDid)).toBe(true);
      expect(isValidUserIdFormat(sampleSai)).toBe(false);
      expect(isValidUserIdFormat('kasse:7x9@did:key:z6MkuT52y5aBqB9R5e6v18c8P4h5M8Z7v')).toBe(false);

      expect(isValidUserIdFormat('')).toBe(false);
      expect(isValidUserIdFormat('did:key:short')).toBe(false);
      expect(isValidUserIdFormat(`kasse@${sampleDid}`)).toBe(false);
      expect(isValidUserIdFormat(`alice:work@did:key: z6MkuT52y5aBqB9R5e6v18c8P4h5M8Z7v`)).toBe(false);
    });

    it('extractHumocoDeepLink unwraps hard line breaks and strips trailing punctuation', () => {
      const wrapped = `Hier mein Link:\nhumoco://contact?did=${encodeURIComponent(sampleDid)}\n&name=Alice.`;
      expect(extractHumocoDeepLink(wrapped)).toBe(
        `humoco://contact?did=${encodeURIComponent(sampleDid)}&name=Alice`
      );
      expect(extractHumocoDeepLink('no humoco scheme here')).toBeNull();
      expect(extractHumocoDeepLink(null)).toBeNull();
    });

    it('extractCardPayload extracts card URIs and JSON envelopes while rejecting arbitrary HTTP links', () => {
      const envJson = JSON.stringify({ card_wire: 'hdr.payload.sig', did: sampleDid });
      const wire = 'eyJhbGciOiJFZERTQSJ9.e30.sig~WyJzYWx0IiwyLHsiayI6Im5hbWUifV0~';
      const [part1, part2] = wire.split('~');
      const multilineUri = `Bitte öffnen:\nhumoco://card?c=${part1}~\n${part2}~!`;
      expect(extractCardPayload(multilineUri)).toBe(`humoco://card?c=${wire}`);

      const wrappedJson = `Kontaktkarte:\n${envJson}\nDanke!`;
      expect(extractCardPayload(wrappedJson)).toBe(envJson);

      expect(extractCardPayload('https://example.com/card?c=hdr.payload.sig')).toBeNull();
    });

    it('parseHumocoInput discriminates payment, card, contact, and embedded DID inputs', () => {
      const payUri = `humoco://pay?to=${encodeURIComponent(sampleDid)}&amount=12.50&note=Honig`;
      const payRes = parseHumocoInput(`Bitte zahlen: ${payUri}`);
      expect(payRes).toEqual({
        kind: 'payment',
        uri: payUri,
        payment: {
          to: sampleDid,
          name: undefined,
          standardUuid: undefined,
          standardName: undefined,
          unit: undefined,
          amount: '12.50',
          note: 'Honig',
          isTest: undefined,
        },
      });

      const contactRes = parseHumocoInput(`humoco://contact?did=${encodeURIComponent(sampleDid)}&name=Alice`);
      expect(contactRes).toEqual({
        kind: 'contact',
        contact: {
          did: sampleDid,
          name: 'Alice',
          syncUrls: undefined,
        },
      });

      const didRes = parseHumocoInput(`Meine ID im Chat lautet "${sampleDid}", bitte melden.`);
      expect(didRes).toEqual({ kind: 'did', did: sampleDid });
      expect(parseHumocoInput(`Meine ID im Chat lautet "${sampleSai}", bitte melden.`)).toBeNull();

      const header = toBase64Url({ alg: 'EdDSA' });
      const payload = toBase64Url({ did: sampleDid });
      const cardWire = `${header}.${payload}.sig`;
      const cardJson = JSON.stringify({ card_wire: cardWire });
      const cardUriRes = parseHumocoInput(`humoco://card?c=${cardWire}`);
      expect(cardUriRes).toEqual({
        kind: 'card',
        payload: `humoco://card?c=${cardWire}`,
        card: {
          cardWire,
          hops: 1,
          envelopeJson: JSON.stringify({ card_wire: cardWire, hops: 1 }),
        },
      });
      expect('did' in (cardUriRes as object)).toBe(false);

      const cardJsonRes = parseHumocoInput(cardJson);
      expect(cardJsonRes).toEqual({
        kind: 'card',
        payload: cardJson,
        card: {
          cardWire,
          hops: 1,
          envelopeJson: cardJson,
        },
      });
      expect('did' in (cardJsonRes as object)).toBe(false);

      expect(parseHumocoInput('plain text without humoco uri')).toBeNull();
      expect(parseHumocoInput(`invalid@${sampleDid}`)).toBeNull();
      expect(parseHumocoInput(`humoco://pay?to=${encodeURIComponent(sampleDid)}&amount=10&v=2`)).toBeNull();
      expect(parseHumocoInput(`humoco://pay?to=${encodeURIComponent(sampleDid)}&amount=10&v=0`)).toBeNull();
      expect(parseHumocoInput(`humoco://pay?to=${encodeURIComponent(sampleDid)}&amount=10&v=1`)?.kind).toBe('payment');
    });

    it('normalizeUserIdInput extracts canonical user IDs and leaves signed card envelopes to backend verification', () => {
      const header = toBase64Url({ alg: 'EdDSA' });
      const payload = toBase64Url({ did: sampleDid });
      const cardWire = `${header}.${payload}.sig`;
      const cardJson = JSON.stringify({ card_wire: cardWire });

      expect(normalizeUserIdInput(`humoco://pay?to=${encodeURIComponent(sampleDid)}&amount=5`)).toBe(sampleDid);
      expect(normalizeUserIdInput(`humoco://contact?did=${encodeURIComponent(sampleSai)}`)).toBeNull();
      expect(normalizeUserIdInput(`humoco://contact?did=${encodeURIComponent(sampleDid)}`)).toBe(sampleDid);
      expect(normalizeUserIdInput(`humoco://card?c=${cardWire}`)).toBeNull();
      expect(normalizeUserIdInput(cardJson)).toBeNull();
      expect(normalizeUserIdInput(`Sende an ${sampleDid}!`)).toBe(sampleDid);
      expect(normalizeUserIdInput(`kasse@${sampleDid}`)).toBeNull();
    });

    it('handles typographic quotes, backticks, and case-insensitive did:key prefixes while preserving Base58 case and rejecting prefixed DIDs', () => {
      const mixedCaseDid = `DID:KEY:z6MkuT52y5aBqB9R5e6v18c8P4h5M8Z7v`;
      expect(parseContactCard(`„${sampleDid}“`)).toEqual({ did: sampleDid });
      expect(parseContactCard(`«${sampleSai}»`)).toBeNull();
      expect(parseContactCard(`\`${mixedCaseDid}\``)).toEqual({ did: sampleDid });
      expect(parseContactCard(`Bitte zahlen an ALICE:3K4@DID:KEY:z6MkuT52y5aBqB9R5e6v18c8P4h5M8Z7v!`)).toBeNull();

      const wrappedPay = `Bitte überweise:\nhumoco://pay?to=did:key:\nz6MkuT52y5aBqB9R5e6v18c8P4h5M8Z7v&amount=10`;
      const payParsed = parsePaymentRequest(wrappedPay);
      expect(payParsed?.to).toBe(sampleDid);
      expect(payParsed?.amount).toBe('10');

      const quotedContact = `»HUMOCO://contact?did=${encodeURIComponent(mixedCaseDid)}&name=Bob«`;
      expect(parseContactCard(quotedContact)).toEqual({
        did: sampleDid,
        name: 'Bob',
        syncUrls: undefined,
      });

      // Legacy prefixed IDs must remain rejected (fail-closed)
      expect(parseContactCard(`„kasse@${sampleDid}“`)).toBeNull();
    });

    it('H8/F6: rejects malformed humoco://contact URIs without falling back and rejects legacy card envelopes', () => {
      // Invalid prefix inside humoco://contact URI must fail closed (never fall through to embedded did:key)
      expect(parseContactCard(`humoco://contact?did=bad!prefix@${sampleDid}&name=Evil`)).toBeNull();
      expect(parseContactCard(`humoco://contact?name=NoDid`)).toBeNull();
      // Embedded chat text with punctuation prefix must never fall back to bare root did:key
      expect(parseContactCard(`Bitte an bad!prefix@${sampleDid} zahlen`)).toBeNull();

      // F6: Legacy card+sig or envelope without card_wire must be rejected
      expect(extractCardPayload(JSON.stringify({ card: { name: 'Legacy' }, sig: 'abc' }))).toBeNull();
      expect(extractCardPayload(JSON.stringify({ envelope: { did: sampleDid } }))).toBeNull();
      expect(extractCardPayload(JSON.stringify({ did: sampleDid }))).toBeNull();
      expect(parseHumocoInput(JSON.stringify({ card: { name: 'Legacy' }, sig: 'abc' }))).toBeNull();
    });

    it('normalizeSyncUrlInput normalizes schemes, loopback HTTP, default ports, subpaths, and rejects non-HTTP schemes', () => {
      expect(normalizeSyncUrlInput('')).toBe('');
      expect(normalizeSyncUrlInput('   \t ')).toBe('');
      expect(normalizeSyncUrlInput('sync.example.org')).toBe('https://sync.example.org/sync.php');
      expect(normalizeSyncUrlInput('http://remote.example/api/')).toBe('https://remote.example/api/sync.php');
      expect(normalizeSyncUrlInput('HTTP://LOCALHOST:8080/')).toBe('http://localhost:8080/sync.php');
      expect(normalizeSyncUrlInput('http://127.0.0.1:80')).toBe('http://127.0.0.1/sync.php');
      expect(normalizeSyncUrlInput('http://[::1]:8080/node')).toBe('http://[::1]:8080/node/sync.php');
      expect(normalizeSyncUrlInput('https://SYNC.Example.ORG:443/sync.php?token=1#frag')).toBe(
        'https://sync.example.org/sync.php'
      );
      expect(normalizeSyncUrlInput('Bitte hier synchronisieren: (https://node.example/sub/sync.php), danke!')).toBe(
        'https://node.example/sub/sync.php'
      );
      expect(normalizeSyncUrlInput('ftp://files.example.org/sync.php')).toBe('');
      expect(normalizeSyncUrlInput('javascript:alert(1)')).toBe('');
      expect(normalizeSyncUrlInput('data:text/html,hi')).toBe('');
      expect(normalizeSyncUrlInput('mailto:alice@example.org')).toBe('');
      expect(normalizeSyncUrlInput('https://user:pass@evil.example/sync.php')).toBe('');
      expect(normalizeSyncUrlInput('sync.example.org:8443')).toBe('https://sync.example.org:8443/sync.php');
      expect(normalizeSyncUrlInput('http://127.0.0.1:18081/d-0123456789abcdef')).toBe('http://127.0.0.1:18081/sync.php');
      expect(normalizeSyncUrlInput('https://sync.example.org/sub/d-A1B2C3D4E5F60718/')).toBe('https://sync.example.org/sub/sync.php');
      expect(normalizeSyncUrlInput('https://sync.example.org/d-xyz')).toBe('https://sync.example.org/d-xyz/sync.php');

      expect(
        parseContactCard(`humoco://contact?did=${encodeURIComponent(sampleDid)}&sync=javascript:alert(1)&sync=https://s1.example`)?.syncUrls
      ).toEqual(['https://s1.example/sync.php']);
    });

    it('covers payment text formatting variants, test flag parsing, contact sync capping, and additional deep-link schemes', () => {
      const uriOnly = buildPaymentRequestUri({ to: sampleDid, amount: '7', unit: 'Minuto', isTest: true });
      expect(uriOnly).toBe(`humoco://pay?to=${encodeURIComponent(sampleDid)}&amount=7&unit=Minuto&test=true&v=1`);

      const fakeT = ((_k: string, opts?: { defaultValue?: string }) => {
        const map: Record<string, string> = {
          'transfer.paymentRequestText.heading': 'Payment Request:',
          'transfer.paymentRequestText.recipient': 'To',
          'transfer.paymentRequestText.currency': 'Unit',
        };
        return map[_k] ?? opts?.defaultValue ?? _k;
      }) as TFunction;
      const unitOnlyText = buildPaymentRequestText(
        { to: sampleDid, name: 'Bob', unit: 'Taler' },
        fakeT,
      );
      expect(unitOnlyText).toContain('Payment Request:');
      expect(unitOnlyText).toContain(`To: Bob (${sampleDid})`);
      expect(unitOnlyText).toContain('Unit: Taler');

      const unitlessAmountUri = buildPaymentRequestUri({ to: sampleDid, amount: 42, note: 'Spende' });
      expect(unitlessAmountUri).toBe(
        `humoco://pay?to=${encodeURIComponent(sampleDid)}&note=Spende&v=1`
      );
      expect(unitlessAmountUri).not.toContain('amount=');

      const unitlessAmountText = buildPaymentRequestText({ to: sampleDid, amount: 42 });
      expect(unitlessAmountText).not.toContain('Betrag:');
      expect(unitlessAmountText).not.toContain('amount=42');

      expect(parsePaymentRequest(`humoco://pay?to=${encodeURIComponent(sampleDid)}&test=1`)?.isTest).toBe(true);
      expect(parsePaymentRequest(`humoco://pay?to=${encodeURIComponent(sampleDid)}&test=false`)?.isTest).toBe(false);

      const contactUri = buildContactUri({
        did: sampleDid,
        syncUrls: ['ftp://bad.example', 'javascript:alert(1)', 'https://s1.example/sync.php', 'https://s2.example', 'https://s3.example'],
      });
      expect(contactUri).toBe(
        `humoco://contact?did=${encodeURIComponent(sampleDid)}&sync=s1.example&sync=s2.example&sync=s3.example`
      );

      expect(extractHumocoDeepLink('Hier:\u200B\u00A0humoco://kit?data=abc123!')).toBe('humoco://kit?data=abc123');
      expect(extractHumocoDeepLink('humoco://recovery-req?id=r1.')).toBe('humoco://recovery-req?id=r1');
      expect(extractHumocoDeepLink('humoco://recovery-reply?share=s1;')).toBe('humoco://recovery-reply?share=s1');
    });

    it('supports humoco://sync URIs, short display URLs, and .json sync lists without /sync.php suffix', () => {
      expect(isSyncListJsonUrl('https://verein.de/sync-list.json')).toBe(true);
      expect(isSyncListJsonUrl('https://verein.de/sync-list.JSON?v=2')).toBe(true);
      expect(isSyncListJsonUrl('https://verein.de/sync.php')).toBe(false);

      expect(normalizeSyncUrlInput('https://verein.de/sync-list.json')).toBe('https://verein.de/sync-list.json');
      expect(normalizeSyncUrlInput('verein.de/community.json?cache=1')).toBe('https://verein.de/community.json');

      expect(formatShortSyncUrl('https://sync.example.org/sync.php')).toBe('https://sync.example.org');
      expect(formatShortSyncUrl('https://sync.example.org/team/sync.php')).toBe('https://sync.example.org/team');
      expect(formatShortSyncUrl('https://verein.de/sync-list.json')).toBe('https://verein.de/sync-list.json');

      expect(formatDisplaySyncUrl('https://www.hmsync.menschlich-miteinander.org/sync.php')).toBe(
        'hmsync.menschlich-miteinander.org',
      );
      expect(formatDisplaySyncUrl('https://sync.example.org/team/sync.php')).toBe(
        'sync.example.org/team',
      );
      expect(formatDisplaySyncUrl('http://127.0.0.1:18081/sync.php')).toBe(
        'http://127.0.0.1:18081',
      );

      const serverLink = buildSyncShareUri('https://sync.example.org/sync.php');
      expect(serverLink).toBe('humoco://sync?url=https%3A%2F%2Fsync.example.org');
      expect(parseSyncUri(serverLink)).toEqual({
        url: 'https://sync.example.org/sync.php',
        isList: false,
      });

      const listLink = buildSyncShareUri('https://verein.de/sync-list.json');
      expect(listLink).toBe('humoco://sync?url=https%3A%2F%2Fverein.de%2Fsync-list.json');
      expect(parseSyncUri(listLink)).toEqual({
        url: 'https://verein.de/sync-list.json',
        isList: true,
      });

      expect(extractHumocoDeepLink(`Schau mal: ${serverLink}!`)).toBe(serverLink);
      expect(normalizeSyncUrlInput(serverLink)).toBe('https://sync.example.org/sync.php');
      expect(normalizeSyncUrlInput(listLink)).toBe('https://verein.de/sync-list.json');
      expect(parseSyncUri('humoco://sync?url=javascript:alert(1)')).toBeNull();
      expect(parseSyncUri('humoco://sync?url=https://user:pass@evil.example/sync.php')).toBeNull();
    });

    it('roundtrips valid 43-char ps (slot_id) and 22-char pt (open_token) on contact and pay URIs while rejecting malformed values', () => {
      const validPs = 'A'.repeat(43);
      const validPt = 'B'.repeat(22);

      const contactUri = buildContactUri({
        did: sampleDid,
        name: 'Elena',
        syncUrls: ['https://sync.example.org/sync.php'],
        postSlotIdB64: validPs,
        postOpenTokenB64: validPt,
      });
      const parsedContact = parseContactCard(contactUri);
      expect(parsedContact?.postSlotIdB64).toBe(validPs);
      expect(parsedContact?.postOpenTokenB64).toBe(validPt);

      const payUri = buildPaymentRequestUri({
        to: sampleDid,
        amount: '15',
        unit: 'Taler',
        postSlotIdB64: validPs,
        postOpenTokenB64: validPt,
      });
      const parsedPay = parsePaymentRequest(payUri);
      expect(parsedPay?.postSlotIdB64).toBe(validPs);
      expect(parsedPay?.postOpenTokenB64).toBe(validPt);

      // Invalid ps/pt lengths must be dropped silently instead of corrupting downstream decode
      const badPay = parsePaymentRequest(
        `humoco://pay?to=${encodeURIComponent(sampleDid)}&ps=tooShort&pt=not22chars&v=1`,
      );
      expect(badPay?.postSlotIdB64).toBeUndefined();
      expect(badPay?.postOpenTokenB64).toBeUndefined();
    });

    it('decodes 43-char base64url slot hints into 64 lowercase hex and rejects invalid inputs', async () => {
      const { base64UrlToHex64 } = await import('../humocoUri');
      const allZeroSlot = 'A'.repeat(43);
      expect(base64UrlToHex64(allZeroSlot)).toBeUndefined();

      // Non-zero 32-byte vector using both URL-safe '-' and '_' plus bytes < 0x10 and >= 0xa0
      expect(base64UrlToHex64('-AX7_wQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8')).toBe(
        'f805fbff0405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f',
      );

      // Standard-length invalid lengths, padding, or non-base64 chars return undefined
      expect(base64UrlToHex64('short')).toBeUndefined();
      expect(base64UrlToHex64(`${'A'.repeat(42)}=`)).toBeUndefined();
      expect(base64UrlToHex64('')).toBeUndefined();
      expect(base64UrlToHex64(null)).toBeUndefined();
    });

    it('extracts wrapped humoco://peer URIs via extractHumocoDeepLink and extractPeerUri', () => {
      const wrapped =
        'Verbinde dich:\nhumoco://peer?v=1&addrs=192.168.2.10:47800&\nepk=0011&tok=2233&label=Alice!';
      const expected = 'humoco://peer?v=1&addrs=192.168.2.10:47800&epk=0011&tok=2233&label=Alice';
      expect(extractHumocoDeepLink(wrapped)).toBe(expected);
      expect(extractPeerUri(wrapped)).toBe(expected);
      expect(extractPeerUri('humoco://pay?to=did:key:abc&amount=5')).toBeNull();
      expect(extractPeerUri('https://example.org')).toBeNull();
    });

    it('builds and parses valid humoco://cell links while rejecting malformed net_id or insecure http URLs', () => {
      const net = 'a'.repeat(64);
      const uri = buildCellUri({
        networkId: net,
        bootstrapUrl: 'https://cell.verein.example/node',
        claimCode: 'VEREIN-START-1',
        preferredServerId: 2,
        cellNameHint: 'Dorf-Verein',
      });
      const parsed = parseCellUri(uri);
      expect(parsed).toEqual({
        networkId: net,
        bootstrapUrl: 'https://cell.verein.example/node',
        claimCode: 'VEREIN-START-1',
        preferredServerId: 2,
        cellNameHint: 'Dorf-Verein',
      });
      expect(parseHumocoInput(uri)).toEqual({ kind: 'cell', cell: parsed });
      expect(parseCellUri(`humoco://cell?net=short&url=https://cell.example`)).toBeNull();
      expect(parseCellUri(`humoco://cell?net=${net}&url=http://public-non-tls.example`)).toBeNull();
      expect(parseCellUri(`humoco://cell?net=${net}&url=http://127.0.0.1:8080`)?.bootstrapUrl).toBe(
        'http://127.0.0.1:8080',
      );
    });

    it('buildContactSyncDescriptors attaches decoded 64-hex slotId only to index 0, normalizes, deduplicates, and caps at 3', () => {
      const rawBytes = new Uint8Array(32).fill(0xab);
      const slotB64 = Buffer.from(rawBytes)
        .toString('base64')
        .replace(/\+/g, '-')
        .replace(/\//g, '_')
        .replace(/=+$/, '');
      const expectedHex = 'ab'.repeat(32);

      const descriptors = buildContactSyncDescriptors(
        [
          'one.example',
          'https://one.example/sync.php/',
          'two.example',
          'three.example',
          'four.example',
        ],
        slotB64,
      );

      expect(descriptors).toHaveLength(3);
      expect(descriptors[0]).toEqual({
        writeUrl: 'https://one.example/sync.php',
        readUrl: '',
        dropPub: '',
        failCount: 0,
        status: 'unverified',
        slotId: expectedHex,
      });
      expect(descriptors[1].writeUrl).toBe('https://two.example/sync.php');
      expect(descriptors[1].slotId).toBeUndefined();
      expect(descriptors[2].writeUrl).toBe('https://three.example/sync.php');
      expect(descriptors[2].slotId).toBeUndefined();
    });

    it('rejects all-zero 64-hex slotId, merges descriptors safely, and unwraps multiline humoco://cell URIs', async () => {
      const { base64UrlToHex64, mergeContactSyncDescriptors, extractHumocoDeepLink } = await import('../humocoUri');
      const zeroB64 = Buffer.alloc(32, 0)
        .toString('base64')
        .replace(/\+/g, '-')
        .replace(/\//g, '_')
        .replace(/=+$/, '');
      expect(base64UrlToHex64(zeroB64)).toBeUndefined();
      expect(buildContactSyncDescriptors(['https://one.example'], zeroB64)[0].slotId).toBeUndefined();

      const validSlot = 'aa'.repeat(32);
      const existing = [
        {
          writeUrl: 'https://one.example/sync.php',
          readUrl: '',
          dropPub: '',
          failCount: 0,
          status: 'unverified',
        },
      ];
      const incoming = [
        {
          writeUrl: 'https://one.example/sync.php/',
          readUrl: '',
          dropPub: '',
          failCount: 0,
          status: 'unverified',
          slotId: validSlot,
        },
        {
          writeUrl: 'https://two.example/sync.php',
          readUrl: '',
          dropPub: '',
          failCount: 0,
          status: 'unverified',
        },
      ];
      const { merged, addedCount } = mergeContactSyncDescriptors(existing, incoming);
      expect(addedCount).toBe(2);
      expect(merged).toHaveLength(2);
      expect(merged[0].slotId).toBe(validSlot);

      const wrappedCell = `humoco://cell?net=${'ab'.repeat(32)}&\nurl=https://cell.example/v1/onboarding`;
      expect(extractHumocoDeepLink(wrappedCell)).toBe(
        `humoco://cell?net=${'ab'.repeat(32)}&url=https://cell.example/v1/onboarding`,
      );
    });
  });
});
