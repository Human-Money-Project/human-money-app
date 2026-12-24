#!/usr/bin/env node
/**
 * Zero-dependency offline release signing & verification CLI for `humoco-release-manifest.json`.
 *
 * Subcommands:
 *   generate-key    --out <key.json> --key-id <release-v1|backup-v1> [--passphrase <pw> | --passphrase-env ENV] [--force]
 *   init-draft      --artifacts-dir <dir> --version <semver> --tag <tag> --out <draft.json> [--manifest-seq <n>] [--sync-version <semver>]
 *   sign-manifest   --key <key.json> --input <draft.json> --out <manifest.json> [--artifacts-dir <dir>] [--sums-out <SHA256SUMS.txt>] [--passphrase <pw> | --passphrase-env ENV]
 *   verify-manifest   --manifest <manifest.json> --pubkey <64-hex> [--backup-pubkey <64-hex>]
 *   verify-provenance --artifacts-dir <dir> [--draft <draft.json>] [--expected-tag <tag>] [--expected-version <semver>] [--expected-commit <40-hex>] [--expected-workflow <name>]
 */

import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const MANIFEST_DOMAIN_PREFIX = Buffer.from('HUMOCO-RELEASE-MANIFEST-V1\n', 'utf8');
const KEY_FORMAT_VERSION = 1;
const ED25519_PKCS8_PREFIX = Buffer.from('302e020100300506032b657004220420', 'hex');
const ED25519_SPKI_PREFIX = Buffer.from('302a300506032b6570032100', 'hex');

function assertNonEmptyPassphrase(passphrase) {
    if (typeof passphrase !== 'string' || passphrase.length < 8) {
        throw new Error('Passphrase must be at least 8 characters long.');
    }
}

export function generateEncryptedKeypair({ keyId, passphrase }) {
    if (typeof keyId !== 'string' || !keyId.trim()) {
        throw new Error('keyId must be a non-empty string (e.g. "release-v1").');
    }
    assertNonEmptyPassphrase(passphrase);

    const { publicKey, privateKey } = crypto.generateKeyPairSync('ed25519');
    const pkcs8Der = privateKey.export({ format: 'der', type: 'pkcs8' });
    const spkiDer = publicKey.export({ format: 'der', type: 'spki' });
    const publicKeyHex = spkiDer.subarray(-32).toString('hex');

    const salt = crypto.randomBytes(16);
    const iv = crypto.randomBytes(12);
    const kdfParams = { N: 32768, r: 8, p: 1, maxmem: 64 * 1024 * 1024 };
    const derivedKey = crypto.scryptSync(passphrase, salt, 32, kdfParams);
    const cipher = crypto.createCipheriv('aes-256-gcm', derivedKey, iv);
    const aad = Buffer.from(`humoco-release-key-v1:${keyId}`, 'utf8');
    cipher.setAAD(aad);
    const ciphertext = Buffer.concat([cipher.update(pkcs8Der), cipher.final()]);
    const authTag = cipher.getAuthTag();

    const encryptedKey = {
        format_version: KEY_FORMAT_VERSION,
        algorithm: 'ed25519',
        kdf: 'scrypt',
        kdf_params: { N: 32768, r: 8, p: 1 },
        key_id: keyId,
        public_key_hex: publicKeyHex,
        salt_b64: salt.toString('base64'),
        iv_b64: iv.toString('base64'),
        auth_tag_b64: authTag.toString('base64'),
        ciphertext_b64: ciphertext.toString('base64'),
    };

    return { encryptedKey, publicKeyHex };
}

export function decryptPrivateKey(encryptedKey, passphrase) {
    if (!encryptedKey || encryptedKey.format_version !== KEY_FORMAT_VERSION) {
        throw new Error('Unsupported encrypted release key format.');
    }
    if (typeof passphrase !== 'string' || passphrase.length === 0) {
        throw new Error('Missing passphrase to decrypt release key.');
    }
    const salt = Buffer.from(encryptedKey.salt_b64, 'base64');
    const iv = Buffer.from(encryptedKey.iv_b64, 'base64');
    const authTag = Buffer.from(encryptedKey.auth_tag_b64, 'base64');
    const ciphertext = Buffer.from(encryptedKey.ciphertext_b64, 'base64');
    const params = encryptedKey.kdf_params || { N: 32768, r: 8, p: 1 };
    const derivedKey = crypto.scryptSync(passphrase, salt, 32, {
        ...params,
        maxmem: 64 * 1024 * 1024,
    });

    const decipher = crypto.createDecipheriv('aes-256-gcm', derivedKey, iv);
    decipher.setAAD(Buffer.from(`humoco-release-key-v1:${encryptedKey.key_id}`, 'utf8'));
    decipher.setAuthTag(authTag);
    const pkcs8Der = Buffer.concat([decipher.update(ciphertext), decipher.final()]);
    return crypto.createPrivateKey({ key: pkcs8Der, format: 'der', type: 'pkcs8' });
}

export function sha256AndBytes(filePath) {
    const data = fs.readFileSync(filePath);
    const sha256 = crypto.createHash('sha256').update(data).digest('hex');
    return { sha256, bytes: data.length };
}

export function computeSha256Sums(artifactsDir) {
    const entries = fs.readdirSync(artifactsDir, { withFileTypes: true })
        .filter(
            (d) =>
                d.isFile() &&
                d.name !== 'SHA256SUMS.txt' &&
                d.name !== 'humoco-release-manifest.json' &&
                d.name !== 'humoco-release-manifest.draft.json' &&
                !d.name.endsWith('.idsig'),
        )
        .map((d) => d.name)
        .sort();

    const byName = new Map();
    const lines = [];
    for (const filename of entries) {
        const meta = sha256AndBytes(path.join(artifactsDir, filename));
        byName.set(filename, meta);
        lines.push(`${meta.sha256}  ${filename}`);
    }
    return {
        byName,
        text: lines.length > 0 ? `${lines.join('\n')}\n` : '',
    };
}

function validateManifestPayload(payload) {
    if (!payload || payload.schema_version !== 1) {
        throw new Error('Manifest payload schema_version must equal 1.');
    }
    if (!Number.isInteger(payload.manifest_seq) || payload.manifest_seq < 1) {
        throw new Error('Manifest payload manifest_seq must be a positive integer.');
    }
    if (!payload.app || typeof payload.app.version !== 'string' || !payload.app.version.trim()) {
        throw new Error('Manifest payload app.version is required.');
    }
    if (!String(payload.app.release_url || '').startsWith('https://')) {
        throw new Error('Manifest payload app.release_url must start with https://.');
    }
    for (const [key, artifact] of Object.entries(payload.app.artifacts || {})) {
        if (/-unsigned\.apk$/i.test(String(artifact.filename || ''))) {
            throw new Error(
                `Artifact ${key} refuses unsigned APK filename '${artifact.filename}'. Sign the APK first.`,
            );
        }
        if (!String(artifact.url || '').startsWith('https://')) {
            throw new Error(`Artifact ${key} url must start with https://.`);
        }
        if (!/^[0-9a-f]{64}$/.test(String(artifact.sha256 || ''))) {
            throw new Error(`Artifact ${key} sha256 must be 64 lowercase hex characters.`);
        }
        if (!Number.isInteger(artifact.bytes) || artifact.bytes <= 0) {
            throw new Error(`Artifact ${key} bytes must be a positive integer.`);
        }
    }
    if (!payload.sync || !String(payload.sync.latest_version || '').trim()) {
        throw new Error('Manifest payload sync.latest_version is required.');
    }
    if (!String(payload.sync.php_zip_url || '').startsWith('https://')) {
        throw new Error('Manifest payload sync.php_zip_url must start with https://.');
    }
    if (!String(payload.sync.release_url || '').startsWith('https://')) {
        throw new Error('Manifest payload sync.release_url must start with https://.');
    }
    const syncSha = String(payload.sync.php_zip_sha256 || '');
    if (!/^[0-9a-f]{64}$/.test(syncSha) || /^0+$/.test(syncSha)) {
        throw new Error('Manifest payload sync.php_zip_sha256 must be 64 non-zero lowercase hex characters.');
    }
    if (payload.starter_sync_urls !== undefined) {
        if (!Array.isArray(payload.starter_sync_urls)) {
            throw new Error('Manifest payload starter_sync_urls must be an array.');
        }
        for (const rawUrl of payload.starter_sync_urls) {
            const url = typeof rawUrl === 'string' ? rawUrl.trim() : '';
            if (!url || !url.startsWith('https://') || /[\s\x00-\x1f\x7f]/.test(url)) {
                throw new Error(`Manifest payload starter_sync_urls entry is invalid: ${String(rawUrl)}`);
            }
        }
    }
}

export function normalizeNonZeroSha256(raw, label = 'sha256') {
    const cleaned = String(raw || '')
        .trim()
        .replace(/^sha256:/i, '')
        .toLowerCase();
    if (!/^[0-9a-f]{64}$/.test(cleaned) || /^0+$/.test(cleaned)) {
        throw new Error(`${label} must be 64 non-zero lowercase hex characters.`);
    }
    return cleaned;
}

export function sha256File(filePath) {
    return crypto.createHash('sha256').update(fs.readFileSync(filePath)).digest('hex');
}

export function buildDraftManifest({
    version,
    tag,
    artifactsDir,
    manifestSeq = 1,
    syncVersion = '0.4.2',
    syncPhpZipSha256,
    publishedAt,
}) {
    if (typeof version !== 'string' || !version.trim()) {
        throw new Error('version must be a non-empty string.');
    }
    if (typeof tag !== 'string' || !tag.trim()) {
        throw new Error('tag must be a non-empty string.');
    }
    if (!artifactsDir) {
        throw new Error('artifactsDir is required.');
    }
    const seq = Number(manifestSeq);
    if (!Number.isInteger(seq) || seq < 1) {
        throw new Error('manifestSeq must be a positive integer.');
    }
    if (typeof syncVersion !== 'string' || !syncVersion.trim()) {
        throw new Error('syncVersion must be a non-empty string.');
    }

    const baseUrl = `https://github.com/Human-Money-Project/human-money-app/releases/download/${tag}`;
    const { byName } = computeSha256Sums(artifactsDir);

    const artifactMap = [
        [`human-money-app_${version}_windows-x64-setup.exe`, 'windows-x86_64-nsis'],
        [`human-money-app_${version}_macos-universal.dmg`, 'darwin-universal-dmg'],
        [`human-money-app_${version}_linux-x86_64.AppImage`, 'linux-x86_64-appimage'],
        [`human-money-app_${version}_android-universal.apk`, 'android-universal-apk'],
    ];

    const artifacts = {};
    for (const [filename, key] of artifactMap) {
        const match = byName.get(filename);
        if (match) {
            artifacts[key] = {
                url: `${baseUrl}/${filename}`,
                sha256: match.sha256,
                bytes: match.bytes,
                filename,
            };
        }
    }

    const signedApkName = `human-money-app_${version}_android-universal.apk`;
    const unsignedApkName = `human-money-app_${version}_android-universal-unsigned.apk`;
    if (!artifacts['android-universal-apk'] && byName.has(unsignedApkName)) {
        artifacts['android-universal-apk'] = {
            url: `${baseUrl}/${signedApkName}`,
            sha256: '00'.repeat(32),
            bytes: 0,
            filename: signedApkName,
        };
    }

    return {
        schema_version: 1,
        manifest_seq: seq,
        published_at: publishedAt || new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
        app: {
            version,
            security: false,
            min_safe_version: null,
            requires_backup_notice: false,
            notes_i18n: { en: `Human Money App ${version}`, de: `Human Money App ${version}` },
            release_url: `https://github.com/Human-Money-Project/human-money-app/releases/tag/${tag}`,
            artifacts,
        },
        sync: {
            latest_version: syncVersion,
            min_protocol_version: 1,
            security: false,
            php_zip_url: `https://github.com/Human-Money-Project/human-money-postbox/releases/download/v${syncVersion}/human-money-postbox-php.zip`,
            php_zip_sha256: syncPhpZipSha256
                ? normalizeNonZeroSha256(syncPhpZipSha256, 'sync.php_zip_sha256')
                : '00'.repeat(32),
            release_url: `https://github.com/Human-Money-Project/human-money-postbox/releases/tag/v${syncVersion}`,
        },
    };
}

export function signReleaseManifest({ payload, keyData, privateKey }) {
    validateManifestPayload(payload);
    const payloadBytes = Buffer.from(JSON.stringify(payload), 'utf8');
    const signedBytes = Buffer.concat([MANIFEST_DOMAIN_PREFIX, payloadBytes]);
    const sig = crypto.sign(null, signedBytes, privateKey).toString('hex');
    return {
        payload_b64: payloadBytes.toString('base64'),
        key_id: keyData.key_id,
        sig,
    };
}

export function verifyReleaseManifest({ envelope, activePubkeyHex, backupPubkeyHex }) {
    if (!envelope || typeof envelope !== 'object') {
        throw new Error('Invalid manifest envelope.');
    }
    const pubHex =
        envelope.key_id === 'release-v1'
            ? activePubkeyHex
            : envelope.key_id === 'backup-v1'
              ? backupPubkeyHex
              : null;
    if (!pubHex || !/^[0-9a-f]{64}$/i.test(pubHex)) {
        throw new Error(`No trusted verifying key configured for key_id '${envelope.key_id}'.`);
    }
    if (!/^[0-9a-f]{128}$/i.test(String(envelope.sig || ''))) {
        throw new Error('Manifest sig must be 128 hex characters.');
    }

    const payloadBytes = Buffer.from(String(envelope.payload_b64 || ''), 'base64');
    const signedBytes = Buffer.concat([MANIFEST_DOMAIN_PREFIX, payloadBytes]);
    const spkiDer = Buffer.concat([ED25519_SPKI_PREFIX, Buffer.from(pubHex, 'hex')]);
    const publicKey = crypto.createPublicKey({ key: spkiDer, format: 'der', type: 'spki' });
    const sigBuf = Buffer.from(envelope.sig, 'hex');

    const ok = crypto.verify(null, signedBytes, publicKey, sigBuf);
    if (!ok) {
        throw new Error('Ed25519 manifest signature verification failed.');
    }
    const payload = JSON.parse(payloadBytes.toString('utf8'));
    validateManifestPayload(payload);
    return payload;
}

export const REQUIRED_SIBLING_REPOS = [
    'human-money-core',
    'humoco-proto',
    'humoco-web-of-trust',
    'human-money-postbox',
];

const CI_PROVENANCE_IGNORED_FILES = new Set([
    'SHA256SUMS.ci.txt',
    'SHA256SUMS.txt',
    'humoco-release-manifest.draft.json',
    'humoco-release-manifest.json',
]);

function assertRegularFile(filePath, label) {
    let stat;
    try {
        stat = fs.lstatSync(filePath);
    } catch {
        throw new Error(`${label} not found: ${filePath}`);
    }
    if (!stat.isFile() || stat.isSymbolicLink()) {
        throw new Error(`${label} must be a regular file (not a symlink or directory): ${filePath}`);
    }
}

export function parseSha256SumsText(text) {
    const entries = new Map();
    const lines = String(text || '').split(/\r?\n/);
    for (let i = 0; i < lines.length; i++) {
        const line = lines[i];
        if (!line) continue;
        const match = /^([0-9a-f]{64})  (.+)$/.exec(line);
        if (!match) {
            throw new Error(`Malformed SHA256SUMS.ci.txt line ${i + 1}: '${line}'`);
        }
        const [, expectedSha, filename] = match;
        if (
            filename === '.' ||
            filename === '..' ||
            filename.includes('/') ||
            filename.includes('\\') ||
            filename.includes('\0')
        ) {
            throw new Error(`Invalid filename in SHA256SUMS.ci.txt line ${i + 1}: '${filename}'`);
        }
        if (entries.has(filename)) {
            throw new Error(`Duplicate filename in SHA256SUMS.ci.txt: '${filename}'`);
        }
        entries.set(filename, expectedSha);
    }
    if (entries.size === 0) {
        throw new Error('SHA256SUMS.ci.txt is empty.');
    }
    return entries;
}

export function verifyCiProvenance({
    artifactsDir,
    draftPath,
    expectedTag,
    expectedVersion,
    expectedCommit,
    expectedWorkflow = 'Release Tauri App',
}) {
    if (!artifactsDir) {
        throw new Error('artifactsDir is required.');
    }
    const buildInfoPath = path.join(artifactsDir, 'build-info.json');
    const ciSumsPath = path.join(artifactsDir, 'SHA256SUMS.ci.txt');
    assertRegularFile(buildInfoPath, 'build-info.json');
    assertRegularFile(ciSumsPath, 'SHA256SUMS.ci.txt');

    let info;
    try {
        info = JSON.parse(fs.readFileSync(buildInfoPath, 'utf8'));
    } catch (err) {
        throw new Error(`Failed to parse build-info.json: ${err.message}`);
    }
    if (!info || typeof info !== 'object' || info.schema_version !== 1) {
        throw new Error('build-info.json schema_version must equal 1.');
    }
    if (typeof info.tag !== 'string' || !info.tag.trim()) {
        throw new Error('build-info.json tag is required.');
    }
    if (typeof info.version !== 'string' || !info.version.trim()) {
        throw new Error('build-info.json version is required.');
    }
    if (info.tag.startsWith('draft-v')) {
        if (info.tag !== `draft-v${info.version}`) {
            throw new Error(`build-info.json tag '${info.tag}' does not match version '${info.version}'.`);
        }
    } else if (info.tag.startsWith('v') && info.tag !== `v${info.version}`) {
        throw new Error(`build-info.json tag '${info.tag}' does not match version '${info.version}'.`);
    }
    if (!/^[0-9a-f]{40}$/i.test(String(info.commit || ''))) {
        throw new Error(`build-info.json commit must be a 40-char hex SHA, got '${String(info.commit || '')}'.`);
    }
    if (typeof info.workflow !== 'string' || !info.workflow.trim()) {
        throw new Error('build-info.json workflow is required.');
    }
    if (expectedWorkflow && info.workflow !== expectedWorkflow) {
        throw new Error(`build-info.json workflow '${info.workflow}' does not match expected '${expectedWorkflow}'.`);
    }
    if (!/^[1-9][0-9]*$/.test(String(info.run_id ?? ''))) {
        throw new Error(`build-info.json run_id must be a positive integer string, got '${String(info.run_id ?? '')}'.`);
    }
    if (!/^[1-9][0-9]*$/.test(String(info.run_attempt ?? ''))) {
        throw new Error(
            `build-info.json run_attempt must be a positive integer string, got '${String(info.run_attempt ?? '')}'.`,
        );
    }
    if (info.event !== 'push' && info.event !== 'workflow_dispatch') {
        throw new Error(`build-info.json event must be 'push' or 'workflow_dispatch', got '${String(info.event || '')}'.`);
    }
    if (info.missing_optional_platforms !== undefined && !Array.isArray(info.missing_optional_platforms)) {
        throw new Error('build-info.json missing_optional_platforms must be an array when present.');
    }
    if (!info.sibling_refs || typeof info.sibling_refs !== 'object' || Array.isArray(info.sibling_refs)) {
        throw new Error('build-info.json sibling_refs object is required.');
    }
    for (const repoName of REQUIRED_SIBLING_REPOS) {
        const entry = info.sibling_refs[repoName];
        if (!entry || typeof entry !== 'object') {
            throw new Error(`build-info.json sibling_refs is missing '${repoName}'.`);
        }
        if (typeof entry.ref !== 'string' || !entry.ref.trim()) {
            throw new Error(`build-info.json sibling_refs.${repoName}.ref is required.`);
        }
        if (!/^[0-9a-f]{40}$/i.test(String(entry.commit || ''))) {
            throw new Error(
                `build-info.json sibling_refs.${repoName}.commit must be a 40-char hex SHA, got '${String(entry.commit || '')}'.`,
            );
        }
    }

    if (expectedTag && info.tag !== expectedTag) {
        throw new Error(`build-info.json tag '${info.tag}' does not match expected tag '${expectedTag}'.`);
    }
    if (expectedVersion && info.version !== expectedVersion) {
        throw new Error(`build-info.json version '${info.version}' does not match expected version '${expectedVersion}'.`);
    }
    if (expectedCommit) {
        if (!/^[0-9a-f]{40}$/i.test(expectedCommit)) {
            throw new Error(`expectedCommit must be a 40-char hex SHA, got '${expectedCommit}'.`);
        }
        if (info.commit.toLowerCase() !== expectedCommit.toLowerCase()) {
            throw new Error(`build-info.json commit '${info.commit}' does not match expected commit '${expectedCommit}'.`);
        }
    }

    if (draftPath) {
        assertRegularFile(draftPath, 'draft manifest');
        const draft = JSON.parse(fs.readFileSync(draftPath, 'utf8'));
        if (draft?.app?.version !== info.version) {
            throw new Error(
                `Draft manifest app.version '${String(draft?.app?.version || '')}' does not match build-info.json version '${info.version}'.`,
            );
        }
        const releaseUrl = String(draft?.app?.release_url || '');
        if (!releaseUrl.endsWith(`/releases/tag/${info.tag}`)) {
            throw new Error(
                `Draft manifest app.release_url '${releaseUrl}' does not match build-info.json tag '${info.tag}'.`,
            );
        }
    }

    const expectedSums = parseSha256SumsText(fs.readFileSync(ciSumsPath, 'utf8'));
    if (!expectedSums.has('build-info.json')) {
        throw new Error('SHA256SUMS.ci.txt must include build-info.json.');
    }

    for (const [filename, expectedSha] of expectedSums.entries()) {
        const filePath = path.join(artifactsDir, filename);
        assertRegularFile(filePath, `Artifact '${filename}' listed in SHA256SUMS.ci.txt`);
        const actualSha = sha256File(filePath);
        if (actualSha !== expectedSha) {
            throw new Error(
                `SHA-256 mismatch for '${filename}': SHA256SUMS.ci.txt expects ${expectedSha}, got ${actualSha}.`,
            );
        }
    }

    const dirEntries = fs.readdirSync(artifactsDir, { withFileTypes: true });
    for (const dirent of dirEntries) {
        if (CI_PROVENANCE_IGNORED_FILES.has(dirent.name) || dirent.name.endsWith('.idsig')) {
            continue;
        }
        if (!expectedSums.has(dirent.name)) {
            throw new Error(
                `Unlisted file '${dirent.name}' found in artifacts directory (missing from SHA256SUMS.ci.txt).`,
            );
        }
    }

    return {
        info,
        verifiedFiles: [...expectedSums.keys()].sort(),
    };
}

export function seedBytesToEd25519PrivateKey(seed32) {
    const pkcs8 = Buffer.concat([ED25519_PKCS8_PREFIX, Buffer.from(seed32)]);
    return crypto.createPrivateKey({ key: pkcs8, format: 'der', type: 'pkcs8' });
}

function parseArgs(argv) {
    const args = {};
    const positionals = [];
    for (let i = 0; i < argv.length; i++) {
        const cur = argv[i];
        if (cur.startsWith('--')) {
            const key = cur.slice(2);
            const next = argv[i + 1];
            if (!next || next.startsWith('--')) {
                args[key] = true;
            } else {
                args[key] = next;
                i += 1;
            }
        } else {
            positionals.push(cur);
        }
    }
    return { cmd: positionals[0], args };
}

function resolvePassphrase(args) {
    if (typeof args.passphrase === 'string') {
        return args.passphrase;
    }
    if (typeof args['passphrase-env'] === 'string') {
        const val = process.env[args['passphrase-env']];
        if (!val) {
            throw new Error(`Environment variable ${args['passphrase-env']} is empty or unset.`);
        }
        return val;
    }
    throw new Error('Pass --passphrase <pw> or --passphrase-env <ENV_VAR>.');
}

function main() {
    const { cmd, args } = parseArgs(process.argv.slice(2));
    if (cmd === 'generate-key') {
        const outPath = args.out;
        const keyId = args['key-id'] || 'release-v1';
        if (!outPath) throw new Error('--out <key.json> is required.');
        if (fs.existsSync(outPath) && !args.force) {
            throw new Error(`Refusing to overwrite existing key file '${outPath}' without --force.`);
        }
        const passphrase = resolvePassphrase(args);
        const { encryptedKey, publicKeyHex } = generateEncryptedKeypair({ keyId, passphrase });
        fs.mkdirSync(path.dirname(path.resolve(outPath)), { recursive: true });
        fs.writeFileSync(outPath, `${JSON.stringify(encryptedKey, null, 2)}\n`, { mode: 0o600 });
        console.log(JSON.stringify({ key_id: keyId, public_key_hex: publicKeyHex, out: outPath }));
        return;
    }

    if (cmd === 'init-draft') {
        if (!args['artifacts-dir'] || !args.version || !args.tag || !args.out) {
            throw new Error('--artifacts-dir, --version, --tag, and --out are required.');
        }
        let syncPhpZipSha256;
        if (args['sync-php-zip-sha256']) {
            syncPhpZipSha256 = normalizeNonZeroSha256(
                args['sync-php-zip-sha256'],
                '--sync-php-zip-sha256',
            );
        } else if (args['sync-php-zip']) {
            syncPhpZipSha256 = sha256File(args['sync-php-zip']);
        }
        const draft = buildDraftManifest({
            version: args.version,
            tag: args.tag,
            artifactsDir: args['artifacts-dir'],
            manifestSeq: args['manifest-seq'] ?? 1,
            syncVersion: args['sync-version'] ?? '0.4.2',
            syncPhpZipSha256,
        });
        fs.mkdirSync(path.dirname(path.resolve(args.out)), { recursive: true });
        fs.writeFileSync(args.out, `${JSON.stringify(draft, null, 2)}\n`, 'utf8');
        console.log(`Draft manifest written to ${args.out}`);
        return;
    }

    if (cmd === 'sign-manifest') {
        if (!args.key || !args.input || !args.out) {
            throw new Error('--key, --input, and --out are required.');
        }
        const passphrase = resolvePassphrase(args);
        const keyData = JSON.parse(fs.readFileSync(args.key, 'utf8'));
        const privateKey = decryptPrivateKey(keyData, passphrase);
        const payload = JSON.parse(fs.readFileSync(args.input, 'utf8'));

        if (args['sync-php-zip-sha256']) {
            payload.sync = {
                ...payload.sync,
                php_zip_sha256: normalizeNonZeroSha256(
                    args['sync-php-zip-sha256'],
                    '--sync-php-zip-sha256',
                ),
            };
        } else if (args['sync-php-zip']) {
            payload.sync = {
                ...payload.sync,
                php_zip_sha256: sha256File(args['sync-php-zip']),
            };
        }

        if (args['artifacts-dir']) {
            const { byName, text } = computeSha256Sums(args['artifacts-dir']);
            for (const [key, artifact] of Object.entries(payload.app?.artifacts || {})) {
                const match = byName.get(artifact.filename);
                if (!match) {
                    throw new Error(
                        `Artifact file '${artifact.filename}' (key '${key}') not found in --artifacts-dir '${args['artifacts-dir']}'.`,
                    );
                }
                artifact.sha256 = match.sha256;
                artifact.bytes = match.bytes;
            }
            if (!args['sync-php-zip-sha256'] && !args['sync-php-zip'] && payload.sync?.php_zip_url) {
                const zipName = path.basename(payload.sync.php_zip_url.split('?')[0]);
                const zipMatch = byName.get(zipName);
                if (zipMatch) {
                    payload.sync.php_zip_sha256 = zipMatch.sha256;
                }
            }
            if (args['sums-out']) {
                fs.writeFileSync(args['sums-out'], text, 'utf8');
            }
        }

        const envelope = signReleaseManifest({ payload, keyData, privateKey });
        fs.mkdirSync(path.dirname(path.resolve(args.out)), { recursive: true });
        fs.writeFileSync(args.out, `${JSON.stringify(envelope, null, 2)}\n`, 'utf8');
        console.log(`Signed manifest (${envelope.key_id}) written to ${args.out}`);
        return;
    }

    if (cmd === 'verify-manifest') {
        if (!args.manifest || !args.pubkey) {
            throw new Error('--manifest and --pubkey are required.');
        }
        const envelope = JSON.parse(fs.readFileSync(args.manifest, 'utf8'));
        const payload = verifyReleaseManifest({
            envelope,
            activePubkeyHex: args.pubkey,
            backupPubkeyHex: args['backup-pubkey'],
        });
        console.log(
            `Verified ${envelope.key_id} manifest_seq=${payload.manifest_seq} app=${payload.app.version} sync=${payload.sync.latest_version}`,
        );
        return;
    }

    if (cmd === 'verify-provenance') {
        if (!args['artifacts-dir']) {
            throw new Error('--artifacts-dir is required.');
        }
        const { info, verifiedFiles } = verifyCiProvenance({
            artifactsDir: args['artifacts-dir'],
            draftPath: args.draft,
            expectedTag: args['expected-tag'],
            expectedVersion: args['expected-version'],
            expectedCommit: args['expected-commit'],
            expectedWorkflow: args['expected-workflow'],
        });
        console.log(
            `Verified CI provenance: tag=${info.tag} version=${info.version} commit=${info.commit} run=${info.run_id}#${info.run_attempt} files=${verifiedFiles.length}`,
        );
        for (const repoName of REQUIRED_SIBLING_REPOS) {
            const sib = info.sibling_refs[repoName];
            console.log(`  sibling ${repoName}: ref=${sib.ref} commit=${sib.commit}`);
        }
        return;
    }

    throw new Error('Usage: release-manifest.mjs <generate-key|init-draft|sign-manifest|verify-manifest|verify-provenance> ...');
}

const isCliEntry = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isCliEntry) {
    try {
        main();
    } catch (err) {
        console.error(`ERROR: ${err.message}`);
        process.exit(1);
    }
}
