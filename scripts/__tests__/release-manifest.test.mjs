import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import {
    computeSha256Sums,
    decryptPrivateKey,
    generateEncryptedKeypair,
    parseSha256SumsText,
    seedBytesToEd25519PrivateKey,
    signReleaseManifest,
    verifyCiProvenance,
    verifyReleaseManifest,
} from '../release-manifest.mjs';

const CLI_PATH = path.resolve(import.meta.dirname, '../release-manifest.mjs');

function makeTempDir() {
    return fs.mkdtempSync(path.join(os.tmpdir(), 'humoco-release-cli-'));
}

function makeSamplePayload(filename = 'Human-Money-App_1.0.0_amd64.AppImage') {
    return {
        schema_version: 1,
        manifest_seq: 42,
        published_at: '2026-12-01T12:00:00Z',
        app: {
            version: '1.0.0',
            security: false,
            min_safe_version: null,
            requires_backup_notice: false,
            notes_i18n: { en: 'Initial v1.0.0 release', de: 'Erstes v1.0.0 Release' },
            release_url: 'https://github.com/Human-Money-Project/human-money-app/releases/tag/v1.0.0',
            artifacts: {
                'linux-x86_64-appimage': {
                    url: `https://github.com/Human-Money-Project/human-money-app/releases/download/v1.0.0/${filename}`,
                    sha256: '00'.repeat(32),
                    bytes: 1,
                    filename,
                },
            },
        },
        sync: {
            latest_version: '0.4.2',
            min_protocol_version: 1,
            security: false,
            php_zip_url: 'https://github.com/Human-Money-Project/human-money-postbox/releases/download/v0.4.2/human-money-postbox-php.zip',
            php_zip_sha256: 'aa'.repeat(32),
            release_url: 'https://github.com/Human-Money-Project/human-money-postbox/releases/tag/v0.4.2',
        },
    };
}

// 1. Keypair encryption + decryption + CLI roundtrip + SHA256SUMS computation
{
    const dir = makeTempDir();
    try {
        const keyPath = path.join(dir, 'release-v1.key.json');
        const artifactsDir = path.join(dir, 'artifacts');
        fs.mkdirSync(artifactsDir);
        const appImageBytes = Buffer.from('fake-appimage-binary-content');
        fs.writeFileSync(path.join(artifactsDir, 'Human-Money-App_1.0.0_amd64.AppImage'), appImageBytes);
        fs.writeFileSync(path.join(artifactsDir, 'human-money-postbox-php.zip'), Buffer.from('zip-bytes'));

        const env = { ...process.env, TEST_REL_PW: 'correct-horse-battery-staple' };
        const genOut = JSON.parse(
            execFileSync(
                process.execPath,
                [CLI_PATH, 'generate-key', '--out', keyPath, '--key-id', 'release-v1', '--passphrase-env', 'TEST_REL_PW'],
                { env, encoding: 'utf8' },
            ),
        );
        assert.equal(genOut.key_id, 'release-v1');
        assert.match(genOut.public_key_hex, /^[0-9a-f]{64}$/);

        const draftPath = path.join(dir, 'draft.json');
        const manifestPath = path.join(dir, 'humoco-release-manifest.json');
        const sumsPath = path.join(artifactsDir, 'SHA256SUMS.txt');
        fs.writeFileSync(draftPath, JSON.stringify(makeSamplePayload()), 'utf8');

        execFileSync(
            process.execPath,
            [
                CLI_PATH,
                'sign-manifest',
                '--key', keyPath,
                '--input', draftPath,
                '--out', manifestPath,
                '--artifacts-dir', artifactsDir,
                '--sums-out', sumsPath,
                '--passphrase-env', 'TEST_REL_PW',
            ],
            { env, encoding: 'utf8' },
        );

        const verifyOut = execFileSync(
            process.execPath,
            [CLI_PATH, 'verify-manifest', '--manifest', manifestPath, '--pubkey', genOut.public_key_hex],
            { encoding: 'utf8' },
        );
        assert.match(verifyOut, /Verified release-v1 manifest_seq=42 app=1\.0\.0 sync=0\.4\.2/);

        const envelope = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
        const decoded = verifyReleaseManifest({
            envelope,
            activePubkeyHex: genOut.public_key_hex,
        });
        const expectedAppSha = crypto.createHash('sha256').update(appImageBytes).digest('hex');
        assert.equal(decoded.app.artifacts['linux-x86_64-appimage'].sha256, expectedAppSha);
        assert.equal(decoded.app.artifacts['linux-x86_64-appimage'].bytes, appImageBytes.length);
        assert.equal(
            decoded.sync.php_zip_sha256,
            crypto.createHash('sha256').update(Buffer.from('zip-bytes')).digest('hex'),
        );
        assert.match(fs.readFileSync(sumsPath, 'utf8'), new RegExp(`${expectedAppSha}  Human-Money-App_1\\.0\\.0_amd64\\.AppImage`));
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
}

// 2. Wrong passphrase, tampered manifest, and backup-v1 key rotation
{
    const { encryptedKey, publicKeyHex } = generateEncryptedKeypair({
        keyId: 'backup-v1',
        passphrase: 'strong-passphrase-1',
    });
    assert.throws(() => decryptPrivateKey(encryptedKey, 'wrong-passphrase-2'));

    const privateKey = decryptPrivateKey(encryptedKey, 'strong-passphrase-1');
    const envelope = signReleaseManifest({
        payload: makeSamplePayload(),
        keyData: encryptedKey,
        privateKey,
    });
    const verified = verifyReleaseManifest({
        envelope,
        activePubkeyHex: 'ff'.repeat(32),
        backupPubkeyHex: publicKeyHex,
    });
    assert.equal(verified.manifest_seq, 42);

    // Tamper 1 bit of payload_b64 -> verify MUST throw
    const tampered = {
        ...envelope,
        payload_b64: Buffer.from(
            JSON.stringify({ ...makeSamplePayload(), manifest_seq: 43 }),
            'utf8',
        ).toString('base64'),
    };
    assert.throws(
        () => verifyReleaseManifest({ envelope: tampered, activePubkeyHex: 'ff'.repeat(32), backupPubkeyHex: publicKeyHex }),
        /signature verification failed/,
    );
}

// 3. Cross-check placeholder seed byte 0x51 matches Rust PLACEHOLDER_ACTIVE_RELEASE_PUBKEY_HEX
{
    const priv = seedBytesToEd25519PrivateKey(Buffer.alloc(32, 0x51));
    const envelope = signReleaseManifest({
        payload: makeSamplePayload(),
        keyData: { key_id: 'release-v1' },
        privateKey: priv,
    });
    const verified = verifyReleaseManifest({
        envelope,
        activePubkeyHex: 'c050c5637a44fa8629fff3cccce2300cb362a63d99d95fc54145266f4332445a',
    });
    assert.equal(verified.app.version, '1.0.0');
}

// 4. computeSha256Sums ignores manifest, draft manifest, sums, and .idsig sidecar files
{
    const dir = makeTempDir();
    try {
        fs.writeFileSync(path.join(dir, 'SHA256SUMS.txt'), 'old', 'utf8');
        fs.writeFileSync(path.join(dir, 'humoco-release-manifest.json'), '{}', 'utf8');
        fs.writeFileSync(path.join(dir, 'humoco-release-manifest.draft.json'), '{}', 'utf8');
        fs.writeFileSync(path.join(dir, 'human-money-app_0.11.8_android-universal.apk.idsig'), 'idsig', 'utf8');
        fs.writeFileSync(path.join(dir, 'installer.exe'), Buffer.from('exe'), 'utf8');
        const { byName } = computeSha256Sums(dir);
        assert.deepEqual([...byName.keys()], ['installer.exe']);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
}

// 5. init-draft maps normalized desktop + signed APK filenames, omits .deb from artifacts, and flags unsigned APK
{
    const dir = makeTempDir();
    try {
        const artifactsDir = path.join(dir, 'artifacts');
        fs.mkdirSync(artifactsDir);
        fs.writeFileSync(path.join(artifactsDir, 'human-money-app_0.9.3_windows-x64-setup.exe'), Buffer.from('win'));
        fs.writeFileSync(path.join(artifactsDir, 'human-money-app_0.9.3_macos-universal.dmg'), Buffer.from('mac'));
        fs.writeFileSync(path.join(artifactsDir, 'human-money-app_0.9.3_linux-x86_64.AppImage'), Buffer.from('appimg'));
        fs.writeFileSync(path.join(artifactsDir, 'human-money-app_0.9.3_linux-x86_64.deb'), Buffer.from('deb'));
        fs.writeFileSync(path.join(artifactsDir, 'human-money-app_0.9.3_android-universal-unsigned.apk'), Buffer.from('uapk'));

        const draftOut = path.join(artifactsDir, 'humoco-release-manifest.draft.json');
        execFileSync(
            process.execPath,
            [
                CLI_PATH,
                'init-draft',
                '--artifacts-dir', artifactsDir,
                '--version', '0.9.3',
                '--tag', 'v0.9.3',
                '--manifest-seq', '7',
                '--sync-version', '0.4.2',
                '--out', draftOut,
            ],
            { encoding: 'utf8' },
        );

        const draft = JSON.parse(fs.readFileSync(draftOut, 'utf8'));
        assert.equal(draft.manifest_seq, 7);
        assert.deepEqual(
            Object.keys(draft.app.artifacts).sort(),
            ['android-universal-apk', 'darwin-universal-dmg', 'linux-x86_64-appimage', 'windows-x86_64-nsis'],
        );
        assert.equal(draft.app.artifacts['android-universal-apk'].filename, 'human-money-app_0.9.3_android-universal.apk');
        assert.equal(draft.app.artifacts['android-universal-apk'].bytes, 0);
        assert.equal(draft.sync.latest_version, '0.4.2');

        // computeSha256Sums still includes .deb
        const { byName } = computeSha256Sums(artifactsDir);
        assert.ok(byName.has('human-money-app_0.9.3_linux-x86_64.deb'));

        // Positive baseline with signed APK populates positive byte count
        fs.writeFileSync(path.join(artifactsDir, 'human-money-app_0.9.3_android-universal.apk'), Buffer.from('signed-apk'));
        execFileSync(
            process.execPath,
            [CLI_PATH, 'init-draft', '--artifacts-dir', artifactsDir, '--version', '0.9.3', '--tag', 'v0.9.3', '--out', draftOut],
            { encoding: 'utf8' },
        );
        const signedDraft = JSON.parse(fs.readFileSync(draftOut, 'utf8'));
        assert.equal(signedDraft.app.artifacts['android-universal-apk'].bytes, 10);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
}

// 6. sign-manifest --artifacts-dir fails loudly when a declared artifact is missing
{
    const dir = makeTempDir();
    try {
        const keyPath = path.join(dir, 'release-v1.key.json');
        const artifactsDir = path.join(dir, 'artifacts');
        fs.mkdirSync(artifactsDir);
        const env = { ...process.env, TEST_REL_PW: 'correct-horse-battery-staple' };
        execFileSync(
            process.execPath,
            [CLI_PATH, 'generate-key', '--out', keyPath, '--key-id', 'release-v1', '--passphrase-env', 'TEST_REL_PW'],
            { env, encoding: 'utf8' },
        );

        const draftPath = path.join(dir, 'draft.json');
        const manifestPath = path.join(dir, 'humoco-release-manifest.json');
        fs.writeFileSync(draftPath, JSON.stringify(makeSamplePayload('missing-file.AppImage')), 'utf8');

        assert.throws(
            () =>
                execFileSync(
                    process.execPath,
                    [
                        CLI_PATH,
                        'sign-manifest',
                        '--key', keyPath,
                        '--input', draftPath,
                        '--out', manifestPath,
                        '--artifacts-dir', artifactsDir,
                        '--passphrase-env', 'TEST_REL_PW',
                    ],
                    { env, encoding: 'utf8', stdio: 'pipe' },
                ),
            /not found in --artifacts-dir/,
        );
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
}

// 7. signReleaseManifest refuses unsigned APK filenames
{
    const priv = seedBytesToEd25519PrivateKey(Buffer.alloc(32, 0x51));
    assert.throws(
        () =>
            signReleaseManifest({
                payload: makeSamplePayload('human-money-app_0.9.3_android-universal-unsigned.apk'),
                keyData: { key_id: 'release-v1' },
                privateKey: priv,
            }),
        /refuses unsigned APK filename/,
    );
}

// 8. Reject zero php_zip_sha256, non-HTTPS sync URLs, bad schema_version/manifest_seq/sha256/bytes, and unknown key_id
{
    const { encryptedKey, publicKeyHex } = generateEncryptedKeypair({
        keyId: 'release-v1',
        passphrase: 'strong-passphrase-2',
    });
    const privateKey = decryptPrivateKey(encryptedKey, 'strong-passphrase-2');

    const badZeroSyncSha = makeSamplePayload();
    badZeroSyncSha.sync.php_zip_sha256 = '00'.repeat(32);
    assert.throws(
        () => signReleaseManifest({ payload: badZeroSyncSha, keyData: encryptedKey, privateKey }),
        /php_zip_sha256 must be 64 non-zero lowercase hex/,
    );

    const badHttpZip = makeSamplePayload();
    badHttpZip.sync.php_zip_url = 'http://insecure.example/postbox.zip';
    assert.throws(
        () => signReleaseManifest({ payload: badHttpZip, keyData: encryptedKey, privateKey }),
        /sync\.php_zip_url must start with https:\/\//,
    );

    const badHttpRelease = makeSamplePayload();
    badHttpRelease.sync.release_url = 'http://insecure.example/release';
    assert.throws(
        () => signReleaseManifest({ payload: badHttpRelease, keyData: encryptedKey, privateKey }),
        /sync\.release_url must start with https:\/\//,
    );

    const badSchema = makeSamplePayload();
    badSchema.schema_version = 2;
    assert.throws(
        () => signReleaseManifest({ payload: badSchema, keyData: encryptedKey, privateKey }),
        /schema_version must equal 1/,
    );

    const badSeq = makeSamplePayload();
    badSeq.manifest_seq = 0;
    assert.throws(
        () => signReleaseManifest({ payload: badSeq, keyData: encryptedKey, privateKey }),
        /manifest_seq must be a positive integer/,
    );

    const badArtSha = makeSamplePayload();
    badArtSha.app.artifacts['linux-x86_64-appimage'].sha256 = 'not-hex';
    assert.throws(
        () => signReleaseManifest({ payload: badArtSha, keyData: encryptedKey, privateKey }),
        /sha256 must be 64 lowercase hex/,
    );

    const badBytes = makeSamplePayload();
    badBytes.app.artifacts['linux-x86_64-appimage'].bytes = 0;
    assert.throws(
        () => signReleaseManifest({ payload: badBytes, keyData: encryptedKey, privateKey }),
        /bytes must be a positive integer/,
    );

    const env = signReleaseManifest({
        payload: makeSamplePayload(),
        keyData: encryptedKey,
        privateKey,
    });
    assert.throws(
        () => verifyReleaseManifest({ envelope: { ...env, key_id: 'unknown-v9' }, activePubkeyHex: publicKeyHex }),
        /No trusted verifying key configured for key_id 'unknown-v9'/,
    );
}

// 4. External --sync-php-zip and --sync-php-zip-sha256 keep human-money-postbox-php.zip out of SHA256SUMS.txt
{
    const dir = makeTempDir();
    try {
        const keyPath = path.join(dir, 'release-v1.key.json');
        const artifactsDir = path.join(dir, 'artifacts');
        const externalDir = path.join(dir, 'external');
        fs.mkdirSync(artifactsDir);
        fs.mkdirSync(externalDir);

        const appImageBytes = Buffer.from('appimage-bytes-v0118');
        const phpZipBytes = Buffer.from('postbox-php-zip-bytes-v0414');
        const expectedZipSha = crypto.createHash('sha256').update(phpZipBytes).digest('hex');

        fs.writeFileSync(path.join(artifactsDir, 'human-money-app_0.11.8_linux-x86_64.AppImage'), appImageBytes);
        const externalZipPath = path.join(externalDir, 'human-money-postbox-php.zip');
        fs.writeFileSync(externalZipPath, phpZipBytes);

        const env = { ...process.env, TEST_REL_PW: 'correct-horse-battery-staple' };
        const genOut = JSON.parse(
            execFileSync(
                process.execPath,
                [CLI_PATH, 'generate-key', '--out', keyPath, '--key-id', 'release-v1', '--passphrase-env', 'TEST_REL_PW'],
                { env, encoding: 'utf8' },
            ),
        );

        // init-draft with --sync-php-zip-sha256 embeds real hash directly
        const draftWithShaPath = path.join(dir, 'draft-with-sha.json');
        execFileSync(
            process.execPath,
            [
                CLI_PATH,
                'init-draft',
                '--artifacts-dir', artifactsDir,
                '--version', '0.11.8',
                '--tag', 'v0.11.8',
                '--sync-version', '0.4.14',
                '--sync-php-zip-sha256', `sha256:${expectedZipSha.toUpperCase()}`,
                '--out', draftWithShaPath,
            ],
            { env, encoding: 'utf8' },
        );
        const draftWithSha = JSON.parse(fs.readFileSync(draftWithShaPath, 'utf8'));
        assert.equal(draftWithSha.sync.php_zip_sha256, expectedZipSha);

        // Draft with all-zero placeholder + sign-manifest --sync-php-zip (external)
        const draftZeroPath = path.join(dir, 'draft-zero.json');
        execFileSync(
            process.execPath,
            [
                CLI_PATH,
                'init-draft',
                '--artifacts-dir', artifactsDir,
                '--version', '0.11.8',
                '--tag', 'v0.11.8',
                '--sync-version', '0.4.14',
                '--out', draftZeroPath,
            ],
            { env, encoding: 'utf8' },
        );
        assert.equal(JSON.parse(fs.readFileSync(draftZeroPath, 'utf8')).sync.php_zip_sha256, '00'.repeat(32));

        const manifestFromZip = path.join(dir, 'manifest-zip.json');
        const sumsPath = path.join(artifactsDir, 'SHA256SUMS.txt');
        execFileSync(
            process.execPath,
            [
                CLI_PATH,
                'sign-manifest',
                '--key', keyPath,
                '--input', draftZeroPath,
                '--out', manifestFromZip,
                '--artifacts-dir', artifactsDir,
                '--sums-out', sumsPath,
                '--sync-php-zip', externalZipPath,
                '--passphrase-env', 'TEST_REL_PW',
            ],
            { env, encoding: 'utf8' },
        );
        const verifiedFromZip = verifyReleaseManifest({
            envelope: JSON.parse(fs.readFileSync(manifestFromZip, 'utf8')),
            activePubkeyHex: genOut.public_key_hex,
        });
        assert.equal(verifiedFromZip.sync.php_zip_sha256, expectedZipSha);
        assert.doesNotMatch(fs.readFileSync(sumsPath, 'utf8'), /human-money-postbox-php\.zip/);

        // sign-manifest --sync-php-zip-sha256 overrides all-zero placeholder
        const manifestFromHex = path.join(dir, 'manifest-hex.json');
        execFileSync(
            process.execPath,
            [
                CLI_PATH,
                'sign-manifest',
                '--key', keyPath,
                '--input', draftZeroPath,
                '--out', manifestFromHex,
                '--artifacts-dir', artifactsDir,
                '--sync-php-zip-sha256', expectedZipSha,
                '--passphrase-env', 'TEST_REL_PW',
            ],
            { env, encoding: 'utf8' },
        );
        const verifiedFromHex = verifyReleaseManifest({
            envelope: JSON.parse(fs.readFileSync(manifestFromHex, 'utf8')),
            activePubkeyHex: genOut.public_key_hex,
        });
        assert.equal(verifiedFromHex.sync.php_zip_sha256, expectedZipSha);

        // Rejects all-zero or malformed --sync-php-zip-sha256
        assert.throws(
            () =>
                execFileSync(
                    process.execPath,
                    [
                        CLI_PATH,
                        'sign-manifest',
                        '--key', keyPath,
                        '--input', draftZeroPath,
                        '--out', path.join(dir, 'bad.json'),
                        '--sync-php-zip-sha256', '00'.repeat(32),
                        '--passphrase-env', 'TEST_REL_PW',
                    ],
                    { env, encoding: 'utf8', stdio: 'pipe' },
                ),
            /must be 64 non-zero lowercase hex characters/,
        );
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
}

// 9. verifyCiProvenance validates build-info.json + SHA256SUMS.ci.txt and rejects tampering, unlisted files, and mismatches
{
    const dir = makeTempDir();
    try {
        const artifactsDir = path.join(dir, 'artifacts');
        fs.mkdirSync(artifactsDir);

        const appCommit = 'a'.repeat(40);
        const coreCommit = '1'.repeat(40);
        const protoCommit = '2'.repeat(40);
        const wotCommit = '3'.repeat(40);
        const postboxCommit = '4'.repeat(40);

        const apkName = 'human-money-app_0.12.1_android-fdroid-unsigned.apk';
        const apkPath = path.join(artifactsDir, apkName);
        fs.writeFileSync(apkPath, Buffer.from('unsigned-fdroid-apk-bytes'));

        const info = {
            schema_version: 1,
            tag: 'v0.12.1',
            version: '0.12.1',
            commit: appCommit,
            workflow: 'Release Tauri App',
            run_id: '51433760978',
            run_attempt: '1',
            event: 'push',
            built_at: '2026-12-23T21:00:00Z',
            android_channels: ['apk', 'fdroid', 'play'],
            missing_optional_platforms: [],
            sibling_refs: {
                'human-money-core': { ref: 'dev', commit: coreCommit },
                'humoco-proto': { ref: 'dev', commit: protoCommit },
                'humoco-web-of-trust': { ref: 'dev', commit: wotCommit },
                'human-money-postbox': { ref: 'dev', commit: postboxCommit },
            },
        };
        const buildInfoPath = path.join(artifactsDir, 'build-info.json');
        fs.writeFileSync(buildInfoPath, JSON.stringify(info, null, 2) + '\n', 'utf8');

        const draftPath = path.join(artifactsDir, 'humoco-release-manifest.draft.json');
        fs.writeFileSync(
            draftPath,
            JSON.stringify({
                app: {
                    version: '0.12.1',
                    release_url: 'https://github.com/Human-Money-Project/human-money-app/releases/tag/v0.12.1',
                },
            }),
            'utf8',
        );

        const writeSums = () => {
            const biSha = crypto.createHash('sha256').update(fs.readFileSync(buildInfoPath)).digest('hex');
            const apkSha = crypto.createHash('sha256').update(fs.readFileSync(apkPath)).digest('hex');
            fs.writeFileSync(
                path.join(artifactsDir, 'SHA256SUMS.ci.txt'),
                `${biSha}  build-info.json\n${apkSha}  ${apkName}\n`,
                'utf8',
            );
        };
        writeSums();

        // Positive baseline (direct + CLI)
        const res = verifyCiProvenance({
            artifactsDir,
            draftPath,
            expectedTag: 'v0.12.1',
            expectedVersion: '0.12.1',
            expectedCommit: appCommit.toUpperCase(),
        });
        assert.equal(res.info.tag, 'v0.12.1');
        assert.deepEqual(res.verifiedFiles, ['build-info.json', apkName]);

        const cliOut = execFileSync(
            process.execPath,
            [
                CLI_PATH,
                'verify-provenance',
                '--artifacts-dir', artifactsDir,
                '--draft', draftPath,
                '--expected-tag', 'v0.12.1',
                '--expected-commit', appCommit,
            ],
            { encoding: 'utf8' },
        );
        assert.match(cliOut, /Verified CI provenance: tag=v0\.12\.1 version=0\.12\.1/);
        assert.match(cliOut, /sibling human-money-core: ref=dev commit=1{40}/);

        // Reject tampered APK bytes
        fs.writeFileSync(apkPath, Buffer.from('tampered-apk-bytes'));
        assert.throws(
            () => verifyCiProvenance({ artifactsDir, draftPath, expectedTag: 'v0.12.1' }),
            /SHA-256 mismatch for 'human-money-app_0\.12\.1_android-fdroid-unsigned\.apk'/,
        );
        fs.writeFileSync(apkPath, Buffer.from('unsigned-fdroid-apk-bytes'));

        // Reject unlisted extra file
        const roguePath = path.join(artifactsDir, 'rogue-extra.exe');
        fs.writeFileSync(roguePath, Buffer.from('evil'));
        assert.throws(
            () => verifyCiProvenance({ artifactsDir, draftPath }),
            /Unlisted file 'rogue-extra\.exe'/,
        );
        fs.unlinkSync(roguePath);

        // Reject mismatched tag / commit / workflow / missing sibling SHA
        assert.throws(
            () => verifyCiProvenance({ artifactsDir, expectedTag: 'v0.99.0' }),
            /does not match expected tag 'v0\.99\.0'/,
        );
        assert.throws(
            () => verifyCiProvenance({ artifactsDir, expectedCommit: 'b'.repeat(40) }),
            /does not match expected commit/,
        );
        assert.throws(
            () => verifyCiProvenance({ artifactsDir, expectedWorkflow: 'Other Workflow' }),
            /does not match expected 'Other Workflow'/,
        );

        const badInfo = structuredClone(info);
        badInfo.sibling_refs['humoco-proto'].commit = 'short';
        fs.writeFileSync(buildInfoPath, JSON.stringify(badInfo), 'utf8');
        writeSums();
        assert.throws(
            () => verifyCiProvenance({ artifactsDir }),
            /sibling_refs\.humoco-proto\.commit must be a 40-char hex SHA/,
        );

        // Reject malformed / traversal / duplicate entries in SHA256SUMS.ci.txt
        assert.throws(() => parseSha256SumsText('not-a-sum\n'), /Malformed SHA256SUMS\.ci\.txt/);
        assert.throws(
            () => parseSha256SumsText(`${'a'.repeat(64)}  ../escape.apk\n`),
            /Invalid filename in SHA256SUMS\.ci\.txt/,
        );
        assert.throws(
            () => parseSha256SumsText(`${'a'.repeat(64)}  dup.apk\n${'b'.repeat(64)}  dup.apk\n`),
            /Duplicate filename in SHA256SUMS\.ci\.txt/,
        );

        // Restore valid build-info and check draft mismatch & missing build-info in sums
        fs.writeFileSync(buildInfoPath, JSON.stringify(info), 'utf8');
        const apkShaOnly = crypto.createHash('sha256').update(fs.readFileSync(apkPath)).digest('hex');
        fs.writeFileSync(path.join(artifactsDir, 'SHA256SUMS.ci.txt'), `${apkShaOnly}  ${apkName}\n`, 'utf8');
        assert.throws(
            () => verifyCiProvenance({ artifactsDir }),
            /must include build-info\.json/,
        );
        writeSums();
        fs.writeFileSync(
            draftPath,
            JSON.stringify({
                app: {
                    version: '0.12.0',
                    release_url: 'https://github.com/Human-Money-Project/human-money-app/releases/tag/v0.12.0',
                },
            }),
            'utf8',
        );
        assert.throws(
            () => verifyCiProvenance({ artifactsDir, draftPath }),
            /does not match build-info\.json version/,
        );

        // Reject missing SHA256SUMS.ci.txt
        fs.unlinkSync(path.join(artifactsDir, 'SHA256SUMS.ci.txt'));
        assert.throws(
            () => verifyCiProvenance({ artifactsDir }),
            /SHA256SUMS\.ci\.txt not found/,
        );
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
}

console.log('All release-manifest CLI tests passed.');
