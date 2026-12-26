#!/usr/bin/env node
// scripts/capture-store-screenshots.mjs
// Generates real portrait phone screenshots (400x800, 2:1 max ratio) for Fastlane / F-Droid / Play Store
// using a live FreeTaler flow (Alice & Bob) via e2e-arena.mjs + e2e-pilot.mjs.
//
// Outputs:
//   fastlane/metadata/android/de-DE/images/phoneScreenshots/{1..5}.png
//   fastlane/metadata/android/en-US/images/phoneScreenshots/{1..5}.png
//
// Usage:
//   node scripts/capture-store-screenshots.mjs [--out-base fastlane/metadata/android]

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { spawn, execFileSync } from 'node:child_process';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const APP_ROOT = path.resolve(__dirname, '..');
const ARENA_JS = path.join(__dirname, 'e2e-arena.mjs');
const PILOT_JS = path.join(__dirname, 'e2e-pilot.mjs');

const args = process.argv.slice(2);
const outIdx = args.indexOf('--out-base');
const OUT_BASE = outIdx >= 0
    ? path.resolve(args[outIdx + 1])
    : path.join(APP_ROOT, 'fastlane', 'metadata', 'android');

const onlyIdx = args.indexOf('--only');
const ONLY_LOCALE = onlyIdx >= 0 ? args[onlyIdx + 1] : '';
if (ONLY_LOCALE && ONLY_LOCALE !== 'de-DE' && ONLY_LOCALE !== 'en-US') {
    throw new Error(`Invalid --only value '${ONLY_LOCALE}' (expected 'de-DE' or 'en-US')`);
}
const BASE_DIR = fs.mkdtempSync(path.join(os.tmpdir(), 'humoco-store-shots-'));
const PASSWORD = 'StoreShotPassword123!';
const VIEWPORT_W = 400;
const VIEWPORT_H = 800;

function sleep(ms) {
    return new Promise((r) => setTimeout(r, ms));
}

function addrOf(agent) {
    return path.join(BASE_DIR, 'agents', agent, 'pilot.addr');
}

function runNode(script, scriptArgs) {
    return execFileSync(process.execPath, [script, ...scriptArgs], {
        cwd: APP_ROOT,
        encoding: 'utf8',
    }).trim();
}

function arena(cmdArgs) {
    const out = runNode(ARENA_JS, [...cmdArgs, '--dir', BASE_DIR]);
    try {
        return JSON.parse(out);
    } catch {
        return out;
    }
}

function pilot(cmd, agent, ...rest) {
    return runNode(PILOT_JS, [cmd, addrOf(agent), ...rest]);
}

function pilotEval(agent, js) {
    return pilot('eval', agent, js);
}

function snapJson(agent) {
    return JSON.parse(pilot('snapshot', agent, '--json'));
}

async function waitForText(agent, regex, timeoutMs = 15000) {
    const deadline = Date.now() + timeoutMs;
    let lastSnap = null;
    while (Date.now() < deadline) {
        lastSnap = snapJson(agent);
        if (lastSnap.lines.some((l) => regex.test(l))) {
            return lastSnap;
        }
        await sleep(250);
    }
    throw new Error(
        `Timed out waiting for ${regex} on ${agent}. Last lines:\n${(lastSnap?.lines || []).join('\n')}`
    );
}

async function clickByPattern(agent, regex) {
    const snap = snapJson(agent);
    const line = snap.lines.find((l) => regex.test(l) && /\[@e\d+\]$/.test(l));
    if (!line) {
        throw new Error(`Control matching ${regex} not found on ${agent}.\nVisible:\n${snap.lines.join('\n')}`);
    }
    const ref = /\[(@e\d+)\]$/.exec(line)[1];
    pilot('click', agent, ref);
    return ref;
}

async function clickOptional(agent, regex) {
    const snap = snapJson(agent);
    const line = snap.lines.find((l) => regex.test(l) && /\[@e\d+\]$/.test(l));
    if (!line) return false;
    const ref = /\[(@e\d+)\]$/.exec(line)[1];
    pilot('click', agent, ref);
    return true;
}

async function fillByPattern(agent, regex, value) {
    const snap = snapJson(agent);
    const line = snap.lines.find((l) => regex.test(l) && /\[@e\d+\]$/.test(l));
    if (!line) {
        throw new Error(`Input matching ${regex} not found on ${agent}.\nVisible:\n${snap.lines.join('\n')}`);
    }
    const ref = /\[(@e\d+)\]$/.exec(line)[1];
    pilot('fill', agent, ref, value);
    return ref;
}

async function settle(agent, ms = 450) {
    try {
        pilot('scroll-top', agent);
    } catch {
        // Ignore if not scrollable
    }
    await sleep(ms);
}

async function waitForUnlockOrDashboard(agent, timeoutMs = 20000) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
        const snap = snapJson(agent);
        if (snap.lines.some((l) => /# H1: (Dashboard|Übersicht)/i.test(l))) {
            return;
        }
        const pwLine = snap.lines.find((l) => /input\(password\)/.test(l) && /\[@e\d+\]$/.test(l));
        if (pwLine) {
            const ref = /\[(@e\d+)\]$/.exec(pwLine)[1];
            pilot('fill', agent, ref, PASSWORD);
            await sleep(150);
            const clicked = await clickOptional(agent, /button "(Anmelden|Entsperren|Login|Unlock|Öffnen|Open)"/i);
            if (!clicked) {
                pilot('key', agent, 'Enter');
            }
            await sleep(500);
            continue;
        }
        const openBtn = snap.lines.find((l) => /Alice|Bob/.test(l) && /button /.test(l) && /\[@e\d+\]$/.test(l));
        if (openBtn && !pwLine) {
            const ref = /\[(@e\d+)\]$/.exec(openBtn)[1];
            pilot('click', agent, ref);
            await sleep(300);
            continue;
        }
        await sleep(250);
    }
    throw new Error(`Timed out waiting for unlocked Dashboard on ${agent}`);
}

async function setLanguageAndReload(agent, lang) {
    pilotEval(agent, `localStorage.setItem('app_language', ${JSON.stringify(lang)}); 'OK'`);
    pilotEval(agent, `window.location.reload(); 'OK'`);
    await sleep(900);
    assert.equal(pilot('wait-ready', agent, '--timeout', '20000'), 'READY');
    await waitForUnlockOrDashboard(agent);
    pilot('resize', agent, String(VIEWPORT_W), String(VIEWPORT_H));
    await settle(agent, 600);
}

async function createProfileDe(agent, displayName) {
    await clickByPattern(agent, /NEUES PROFIL ERSTELLEN/);
    await waitForText(agent, /Schnellstart: Profil einrichten/);
    await fillByPattern(agent, /z\. B\. Mein Profil|Mein Sicheres Profil/, displayName);
    await fillByPattern(agent, /"Profil-Passwort"/, PASSWORD);
    await fillByPattern(agent, /"Passwort bestätigen"/, PASSWORD);
    await clickByPattern(agent, /button "Profil erstellen"/);
    await waitForText(agent, /# H1: Dashboard/, 20000);
}

async function openMobileMenu(agent) {
    // On 400x800 mobile shell, open the sidebar drawer via its menu button.
    const snap = snapJson(agent);
    const hasMenu = snap.lines.some((l) => /button "(Navigation öffnen|Open navigation|Menü|Menu|Navigation|Sidebar)"/i.test(l) && /\[@e\d+\]$/.test(l));
    if (hasMenu) {
        await clickByPattern(agent, /button "(Navigation öffnen|Open navigation|Menü|Menu|Navigation|Sidebar)"/i);
        await sleep(300);
    }
}

async function navigateTo(agent, labelRegex) {
    const snap = snapJson(agent);
    const direct = snap.lines.find((l) => labelRegex.test(l) && /\[@e\d+\]$/.test(l));
    if (direct) {
        const ref = /\[(@e\d+)\]$/.exec(direct)[1];
        pilot('click', agent, ref);
        await sleep(450);
        return;
    }
    await openMobileMenu(agent);
    await clickByPattern(agent, labelRegex);
    await sleep(450);
}

async function selectFreeTaler(agent) {
    try {
        const stdSnap = snapJson(agent);
        const stdLine = stdSnap.lines.find((l) => /select /i.test(l) && /\[@e\d+\]$/.test(l));
        if (!stdLine) return;
        const stdRef = /\[(@e\d+)\]$/.exec(stdLine)[1];
        for (const candidate of ['FreeTaler (Nur Test)', 'FreeTaler (Test Only)', 'FreeTaler']) {
            try {
                pilot('select', agent, stdRef, candidate);
                await sleep(300);
                return;
            } catch {
                // try next label
            }
        }
    } catch {
        // Leave default standard if select fails
    }
}

async function captureSet(agent, localeDir, isEn) {
    const outDir = path.join(OUT_BASE, localeDir, 'images', 'phoneScreenshots');
    fs.mkdirSync(outDir, { recursive: true });

    const navDashboard = isEn ? /button "(Dashboard|Home)"/i : /button "(Dashboard|Übersicht)"/i;
    const navSend = isEn ? /button "(Send Vouchers|Send)"/i : /button "(Gutscheine senden|Senden)"/i;
    const navReceive = isEn ? /button "Receive"/i : /button "Empfangen"/i;
    const navCreate = isEn ? /button "(Create Voucher|Create)"/i : /button "(Gutschein erstellen|Erstellen)"/i;
    const navContacts = isEn ? /button "Contacts/i : /button "Kontakte/i;

    // 1. Dashboard with real balance & activity (dismiss transient onboarding checklist so balance + activity fit cleanly)
    await navigateTo(agent, navDashboard);
    await sleep(400);
    for (let i = 0; i < 3; i++) {
        const dismissed = await clickOptional(agent, isEn ? /button "(Dismiss checklist|Dismiss warning|Hide warning)"/i : /button "(Checkliste ausblenden|Warnung ausblenden)"/i);
        if (!dismissed) break;
        await sleep(300);
    }
    await settle(agent, 550);
    // Scroll down slightly only if the balance heading is still near the bottom edge
    pilotEval(agent, `(() => {
        const el = Array.from(document.querySelectorAll('h2,h3')).find(n => /DEIN GUTHABEN|YOUR BALANCES/i.test(n.textContent || ''));
        if (el) {
            const rect = el.getBoundingClientRect();
            if (rect.top > 360) el.scrollIntoView({ block: 'start' });
        }
        return 'OK';
    })()`);
    await sleep(400);
    const p1 = path.join(outDir, '1.png');
    pilot('screenshot', agent, p1);
    console.log(`  📸 [${localeDir}] 1.png (Dashboard)`);

    // 2. Send view (from Dashboard quick action)
    await navigateTo(agent, navDashboard);
    await settle(agent, 300);
    await navigateTo(agent, navSend);
    await settle(agent, 600);
    await fillByPattern(agent, isEn ? /Target amount|Amount|ZIELBETRAG|0\.00|0,00/i : /Zielbetrag|Betrag|0,00|0\.00/i, '5').catch(() => {});
    await fillByPattern(agent, isEn ? /Purpose|Reference/i : /Verwendungszweck/i, isEn ? 'Garden help' : 'Gartenhilfe').catch(() => {});
    await settle(agent, 350);
    const p2 = path.join(outDir, '2.png');
    pilot('screenshot', agent, p2);
    console.log(`  📸 [${localeDir}] 2.png (Send)`);

    // 3. Receive / QR view (go via Dashboard quick action)
    await navigateTo(agent, navDashboard);
    await settle(agent, 300);
    await navigateTo(agent, navReceive);
    await settle(agent, 500);
    await clickOptional(agent, isEn ? /button "(Request|Payment request|QR|Show QR|Share)"/i : /button "(Anfordern|Zahlungsanforderung|QR|QR-Code|Teilen)"/i);
    await settle(agent, 450);
    await selectFreeTaler(agent);
    await fillByPattern(agent, isEn ? /Amount|Betrag|0\.00|0,00/i : /Betrag|0,00|0\.00/i, '5').catch(() => {});
    await clickOptional(agent, isEn ? /button "(Create|Generate|Show QR)"/i : /button "(Erstellen|Anzeigen|QR-Code)"/i);
    await settle(agent, 500);
    const p3 = path.join(outDir, '3.png');
    pilot('screenshot', agent, p3);
    console.log(`  📸 [${localeDir}] 3.png (Receive/QR)`);

    // 4. Create Voucher view
    await navigateTo(agent, navDashboard);
    await settle(agent, 350);
    await navigateTo(agent, navCreate);
    await settle(agent, 600);
    await selectFreeTaler(agent);
    await fillByPattern(agent, isEn ? /AMOUNT|Amount/i : /BETRAG|Betrag/i, '25').catch(() => {});
    await settle(agent, 350);
    const p4 = path.join(outDir, '4.png');
    pilot('screenshot', agent, p4);
    console.log(`  📸 [${localeDir}] 4.png (Create Voucher)`);

    // 5. Contacts view
    await navigateTo(agent, navContacts);
    await settle(agent, 600);
    const p5 = path.join(outDir, '5.png');
    pilot('screenshot', agent, p5);
    console.log(`  📸 [${localeDir}] 5.png (Contacts)`);
}

async function main() {
    let daemonProc = null;
    const logPath = path.join(BASE_DIR, 'arena-daemon.log');
    const logFd = fs.openSync(logPath, 'a');
    daemonProc = spawn(
        process.execPath,
        [ARENA_JS, 'daemon', '--dir', BASE_DIR, '--agents', 'alice,bob'],
        { cwd: APP_ROOT, stdio: ['ignore', logFd, logFd] }
    );
    fs.closeSync(logFd);

    try {
        console.log('[1/5] Starting isolated arena (Alice & Bob)...');
        arena(['wait-arena', '--timeout', '25000']);
        for (const a of ['alice', 'bob']) {
            assert.equal(pilot('wait-ready', a, '--timeout', '25000'), 'READY', `${a} did not become READY`);
        }

        // Force German for initial setup so labels match deterministically
        for (const a of ['alice', 'bob']) {
            pilotEval(a, `localStorage.setItem('app_language', 'de'); window.location.reload(); 'OK'`);
            await sleep(700);
            assert.equal(pilot('wait-ready', a, '--timeout', '20000'), 'READY');
        }

        console.log('[2/5] Creating Alice & Bob profiles and issuing 30 FreeTaler on Alice...');
        await createProfileDe('alice', 'Alice');
        await createProfileDe('bob', 'Bob');

        // Resize Bob for link copy; Alice stays desktop briefly to complete setup easily
        await clickByPattern('alice', /button "Gutschein erstellen"/);
        await waitForText('alice', /GUTSCHEINTYP|BETRAG|Betrag/);
        // Select FreeTaler explicitly (default may be FreeTalent)
        const stdSnap = snapJson('alice');
        const stdLine = stdSnap.lines.find((l) => /select "GUTSCHEINTYP"/i.test(l) && /\[@e\d+\]$/.test(l));
        if (stdLine) {
            const stdRef = /\[(@e\d+)\]$/.exec(stdLine)[1];
            const optsJson = pilotEval('alice', `JSON.stringify(Array.from(document.querySelectorAll('select option')).map(o => ({v: o.value, t: o.textContent})))`);
            let opts = [];
            try {
                const parsed = JSON.parse(optsJson);
                if (Array.isArray(parsed)) opts = parsed;
            } catch {}
            const ft = opts.find((o) => /FreeTaler/i.test(o.t));
            if (ft) {
                pilot('select', 'alice', stdRef, ft.v);
                await sleep(350);
            } else {
                try {
                    pilot('select', 'alice', stdRef, 'FreeTaler');
                    await sleep(350);
                } catch {}
            }
        }
        await fillByPattern('alice', /BETRAG|Betrag/, '30');
        await fillByPattern('alice', /VORNAME|Vorname/, 'Alice').catch(() => {});
        await fillByPattern('alice', /NACHNAME|Nachname/, 'Muster').catch(() => {});
        // Acknowledge honest offline-voucher checkbox (no postbox connected in E2E)
        await clickOptional('alice', /input\(checkbox\).*Offline-Gutschein/i);
        await sleep(250);
        await clickByPattern('alice', /button "Gutschein erstellen"/);
        await waitForText('alice', /# H2: Gutschein erstellen\?/, 10000);
        await clickByPattern('alice', /button "Gutschein erstellen"/);
        await waitForText('alice', /30[.,]00/, 15000);
        console.log('  ✅ Alice issued 30.00 FreeTaler.');

        console.log('[3/5] Sending 12 FreeTaler from Alice to Bob (real offline .transfer)...');
        // Get Bob's receive URI via Quick Contact ("Teilen") modal
        await clickByPattern('bob', /button "Teilen"/i);
        await sleep(500);
        let bobUri = '';
        if (await clickOptional('bob', /button "(Link kopieren|Kopieren|Kontakt-Link kopieren)"/i)) {
            await sleep(250);
            bobUri = pilot('clipboard-get', 'bob');
        }
        pilot('key', 'bob', 'Escape');
        await sleep(250);
        if (bobUri && bobUri.startsWith('humoco://')) {
            console.log('  📎 Copied Bob contact URI.');
            await clickByPattern('alice', /button "Kontakte/i);
            await sleep(400);
            if (await clickOptional('alice', /button "(Kontakt hinzufügen|Hinzufügen|\+ Kontakt)"/i)) {
                await sleep(300);
                await fillByPattern('alice', /Kontakt-Link|humoco:\/\/|Link|Code|einfügen/i, bobUri).catch(() => {});
                await sleep(250);
                await clickOptional('alice', /button "Übernehmen"/i);
                await waitForText('alice', /button "Kontakt speichern"/i, 8000).catch(() => {});
                await sleep(300);
                // Select honest trust level "Freund" so Bob gets a real trust badge in Contacts & Send
                await clickOptional('alice', /radio "Freund/i);
                await sleep(250);
                await clickOptional('alice', /button "(Kontakt speichern|Ohne Einstufung speichern)"/i);
                await sleep(800);
            }
            const cList = snapJson('alice');
            if (cList.lines.some((l) => /button "Dashboard"/i.test(l)) && cList.lines.some((l) => /Bob/.test(l))) {
                console.log('  ✅ Bob saved in Alice contacts as Freund.');
            } else {
                console.log('  [DEBUG contacts after save]', cList.lines.slice(0, 15).join(' | '));
            }
        } else {
            console.log('  ℹ️ Could not auto-copy Bob contact URI (got: ' + bobUri.slice(0, 40) + '); proceeding.');
        }

        // Extract Bob's DID from bobUri for Send recipient field
        let bobDid = '';
        if (bobUri) {
            try {
                const u = new URL(bobUri);
                bobDid = u.searchParams.get('did') || '';
            } catch {}
        }

        // Send 12 FreeTaler from Alice -> Bob via transfer file (navigate via Dashboard first)
        const transferFile = path.join(BASE_DIR, 'exchange', 'alice-to-bob.transfer');
        await navigateTo('alice', /button "Dashboard"/i);
        await sleep(450);
        await clickByPattern('alice', /button "(Gutscheine senden|Senden)"/i);
        await waitForText('alice', /ZIELBETRAG|Zielbetrag|Betrag/i, 10000);
        if (bobDid) {
            await fillByPattern('alice', /Benutzer-ID/i, bobDid).catch(() => {});
            await sleep(250);
        }
        await fillByPattern('alice', /Zielbetrag|Betrag/i, '12').catch(() => {});
        await fillByPattern('alice', /Verwendungszweck/i, 'Nachbarschaftshilfe').catch(() => {});
        await sleep(350);
        pilot('queue-save', 'alice', transferFile);
        await clickOptional('alice', /button "GUTSCHEINE SENDEN"/i);
        await sleep(700);
        await clickOptional('alice', /button "(Jetzt senden|Senden bestätigen|Bestätigen|Trotzdem senden|GUTSCHEINE SENDEN|Datei speichern)"/i);
        // Wait for processing to finish and transfer result view to appear
        await waitForText('alice', /gesendet|Datei speichern|Transfer|Übergeben|Fertig/i, 15000).catch(() => {});
        await sleep(500);
        await clickOptional('alice', /button "(Datei speichern|Als Datei speichern|Transfer.*speichern|Speichern)"/i);
        await sleep(1000);
        if (fs.existsSync(transferFile)) {
            await clickByPattern('bob', /button "Empfangen"/i);
            await sleep(400);
            pilot('queue-open', 'bob', transferFile);
            await clickOptional('bob', /button "(Datei.*wählen|Importieren|Öffnen)"/i);
            await sleep(1000);
            await clickOptional('bob', /button "(Annehmen|Bestätigen|Importieren)"/i);
            await sleep(1000);
            console.log('  ✅ Transfer file exchanged Alice → Bob.');
        } else {
            console.log('  ℹ️ Transfer file not written yet; capturing screenshots with current state.');
        }

        console.log(`[4/5] Resizing Alice to ${VIEWPORT_W}x${VIEWPORT_H} and capturing screenshots (${ONLY_LOCALE || 'de-DE, en-US'})...`);
        pilot('resize', 'alice', String(VIEWPORT_W), String(VIEWPORT_H));
        await settle('alice', 600);
        if (!ONLY_LOCALE || ONLY_LOCALE === 'de-DE') {
            await captureSet('alice', 'de-DE', false);
        }
        if (!ONLY_LOCALE || ONLY_LOCALE === 'en-US') {
            await setLanguageAndReload('alice', 'en');
            await captureSet('alice', 'en-US', true);
        }

        console.log('[5/5] Verifying zero runtime JS errors...');
        const errs = JSON.parse(pilot('errors', 'alice'));
        console.log(`  Runtime errors on Alice: ${errs.length}`);
        if (errs.length > 0) {
            console.log('  ', JSON.stringify(errs));
        }
        console.log('\n✅ Store screenshot capture complete.');
    } catch (err) {
        for (const rel of ['arena-daemon.log', 'agents/alice/app.log', 'agents/bob/app.log']) {
            const p = path.join(BASE_DIR, rel);
            if (fs.existsSync(p)) {
                console.error(`\n--- ${rel} (tail) ---\n${fs.readFileSync(p, 'utf8').slice(-1500)}`);
            }
        }
        throw err;
    } finally {
        try {
            arena(['stop']);
        } catch {
            // ignore
        }
        if (daemonProc && daemonProc.exitCode === null) {
            daemonProc.kill('SIGTERM');
        }
        await sleep(300);
        fs.rmSync(BASE_DIR, { recursive: true, force: true });
    }
}

main().catch((err) => {
    console.error(`\n❌ SCREENSHOT CAPTURE FAILED: ${err.stack || err.message || err}`);
    process.exit(1);
});
