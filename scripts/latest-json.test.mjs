import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  buildLatestJson, findUpdateArtifacts, LatestJsonError, signatureVersion, validateNotes,
  verifyLatestJson,
} from './latest-json.mjs';
import { checkUpdateKey, configuredPublicKey, PLACEHOLDER } from './check-update-key.mjs';

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const notes = '## Version 0.2.0 (2026-12-25)\n\n- Sample update notes.\n';

function fakeSignature(version = '0.2.0', file = 'package') {
  const main = Buffer.concat([Buffer.from('ED'), Buffer.alloc(8), Buffer.alloc(64)]).toString('base64');
  const global = Buffer.alloc(64).toString('base64');
  const text = [
    'untrusted comment: signature from tauri secret key',
    main,
    `trusted comment: timestamp:1790000000\tfile:${file}\tversion:${version}`,
    global,
    '',
  ].join('\n');
  return Buffer.from(text, 'utf8').toString('base64');
}

function withRelease(run, options = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'ligpit-latest-json-'));
  try {
    const version = options.version ?? '0.2.0';
    writeFileSync(join(dir, 'Ligpit.app.tar.gz'), 'mac package');
    writeFileSync(join(dir, 'Ligpit.app.tar.gz.sig'), fakeSignature(options.macVersion ?? version, 'Ligpit.app.tar.gz'));
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe'), 'windows package');
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe.sig'), fakeSignature(options.winVersion ?? version, 'Ligpit_0.2.0_x64-setup.exe'));
    return run(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test('builds one latest.json with version, date, notes, addresses and signatures for both systems', () => {
  withRelease((dir) => {
    const manifest = buildLatestJson({ assetsDir: dir, version: '0.2.0', date: '2026-12-25T12:00:00Z', notes });
    assert.equal(manifest.version, '0.2.0');
    assert.equal(manifest.pub_date, '2026-12-25T12:00:00Z');
    assert.equal(manifest.notes, notes);
    assert.deepEqual(Object.keys(manifest.platforms).sort(), ['darwin-aarch64', 'windows-x86_64']);
    assert.equal(
      manifest.platforms['darwin-aarch64'].url,
      'https://github.com/daydreamingprince/ligpit/releases/download/v0.2.0/Ligpit.app.tar.gz',
    );
    assert.equal(
      manifest.platforms['windows-x86_64'].url,
      'https://github.com/daydreamingprince/ligpit/releases/download/v0.2.0/Ligpit_0.2.0_x64-setup.exe',
    );
    assert.equal(manifest.platforms['darwin-aarch64'].signature, fakeSignature('0.2.0', 'Ligpit.app.tar.gz'));
    assert.equal(verifyLatestJson(manifest, dir, { version: '0.2.0' }), true);
  });
});

test('refuses a signature made for another version and notes that are too long or empty', () => {
  withRelease(
    (dir) => {
      assert.throws(() => buildLatestJson({ assetsDir: dir, version: '0.2.0', date: '2026-12-25T12:00:00Z', notes }), /version 0.1.0, not 0.2.0/);
    },
    { macVersion: '0.1.0' },
  );
  assert.throws(() => validateNotes(''), /empty/);
  assert.throws(() => validateNotes('x'.repeat(20_001)), /longer/);
});

test('verify refuses a wrong address, wrong signature, wrong version or missing file', () => {
  withRelease((dir) => {
    const manifest = buildLatestJson({ assetsDir: dir, version: '0.2.0', date: '2026-12-25T12:00:00Z', notes });
    const wrongUrl = structuredClone(manifest);
    wrongUrl.platforms['darwin-aarch64'].url = 'https://example.invalid/update';
    assert.throws(() => verifyLatestJson(wrongUrl, dir, { version: '0.2.0' }), /address/);
    const wrongSig = structuredClone(manifest);
    wrongSig.platforms['windows-x86_64'].signature = fakeSignature('9.9.9');
    assert.throws(() => verifyLatestJson(wrongSig, dir, { version: '0.2.0' }), /signature/);
    const wrongVersion = structuredClone(manifest);
    wrongVersion.version = '0.3.0';
    assert.throws(() => verifyLatestJson(wrongVersion, dir, { version: '0.2.0' }), /version/);
    rmSync(join(dir, 'Ligpit.app.tar.gz'));
    assert.throws(() => verifyLatestJson(manifest, dir, { version: '0.2.0' }), /missing|expected one/);
  });
});

test('uses the signed Windows setup exe and does not use a legacy nsis zip', () => {
  withRelease((dir) => {
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.nsis.zip'), 'legacy zip');
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.nsis.zip.sig'), fakeSignature('0.2.0', 'Ligpit_0.2.0_x64-setup.nsis.zip'));
    const artifacts = findUpdateArtifacts(dir);
    assert.equal(artifacts.windows.file, 'Ligpit_0.2.0_x64-setup.exe');
    rmSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe'));
    rmSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe.sig'));
    assert.throws(() => findUpdateArtifacts(dir), /Windows updater file|setup\.exe/);
  });
});

test('CLI writes and verifies latest.json and the signing CLI names its version', () => {
  const dir = mkdtempSync(join(tmpdir(), 'ligpit-latest-cli-'));
  try {
    const notesFile = join(dir, 'release-notes.md');
    const out = join(dir, 'latest.json');
    writeFileSync(notesFile, notes);
    writeFileSync(join(dir, 'Ligpit.app.tar.gz'), 'mac package');
    writeFileSync(join(dir, 'Ligpit.app.tar.gz.sig'), fakeSignature('0.2.0', 'Ligpit.app.tar.gz'));
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe'), 'windows package');
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe.sig'), fakeSignature('0.2.0', 'Ligpit_0.2.0_x64-setup.exe'));
    const script = join(repoRoot, 'scripts', 'latest-json.mjs');
    const write = spawnSync(process.execPath, [script, '--assets', dir, '--tag', 'v0.2.0', '--notes', notesFile, '--date', '2026-12-25T12:00:00Z', '--out', out], { encoding: 'utf8' });
    assert.equal(write.status, 0, write.stderr);
    assert.match(write.stdout, /wrote and verified/);
    const check = spawnSync(process.execPath, [script, '--assets', dir, '--verify', '--out', out], { encoding: 'utf8' });
    assert.equal(check.status, 0, check.stderr);
    assert.match(check.stdout, /verified for 0\.2\.0/);
    const manifest = JSON.parse(readFileSync(out, 'utf8'));
    assert.equal(signatureVersion(manifest.platforms['darwin-aarch64'].signature), '0.2.0');
    const bad = spawnSync(process.execPath, [script, '--assets', dir, '--verify', '--out', join(dir, 'missing.json')], { encoding: 'utf8' });
    assert.notEqual(bad.status, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('the checked-in updater public key is the placeholder, refused, or a readable key', () => {
  // The owner's key has to be able to land without turning a required check red.
  const result = checkUpdateKey(repoRoot);
  if (configuredPublicKey(repoRoot) === PLACEHOLDER) {
    assert.equal(result.ok, false);
    assert.match(result.reason, /LIGPIT_UPDATE_PUBLIC_KEY_NOT_SET/);
  } else {
    assert.deepEqual(result, { ok: true, reason: '' });
  }
});

test('the real signing CLI can make a signature whose trusted comment names the version', () => {
  const dir = mkdtempSync(join(tmpdir(), 'ligpit-signer-'));
  try {
    const key = join(dir, 'throwaway.key');
    const file = join(dir, 'payload.bin');
    writeFileSync(file, 'sample');
    const cli = join(repoRoot, 'node_modules', '@tauri-apps', 'cli', 'tauri.js');
    const gen = spawnSync(process.execPath, [cli, 'signer', 'generate', '--write-keys', key, '--password', 'invented-pass', '--force', '--ci'], { encoding: 'utf8' });
    assert.equal(gen.status, 0, gen.stderr);
    const pub = readFileSync(`${key}.pub`, 'utf8').trim();
    const decoded = Buffer.from(pub, 'base64').toString('utf8');
    assert.match(decoded, /^untrusted comment: minisign public key:/);
    const sign = spawnSync(process.execPath, [cli, 'signer', 'sign', '--private-key-path', key, '--password', 'invented-pass', '--app-version', '0.2.0', file], { encoding: 'utf8' });
    assert.equal(sign.status, 0, sign.stderr);
    const sig = readFileSync(`${file}.sig`, 'utf8').trim();
    assert.equal(signatureVersion(sig), '0.2.0');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});


test('release workflow keeps signing secrets only in the signing steps and verifies latest.json before publishing', () => {
  const workflow = readFileSync(join(repoRoot, '.github', 'workflows', 'release.yml'), 'utf8');
  const occurrences = [...workflow.matchAll(/TAURI_SIGNING_PRIVATE_KEY(?:_PASSWORD)?/g)].length;
  // Only the two build steps mention them: env, empty check and stop message.
  assert.equal(occurrences, 16);
  assert.doesNotMatch(workflow, /pull_request_target/);
  assert.doesNotMatch(workflow, /echo[^\n]*\$\{?TAURI_SIGNING_PRIVATE_KEY/);
  assert.match(workflow, /node scripts\/check-update-key\.mjs/);
  assert.match(workflow, /Release stopped: set the TAURI_SIGNING_PRIVATE_KEY and TAURI_SIGNING_PRIVATE_KEY_PASSWORD secrets/);
  assert.match(workflow, /--bundles app,dmg --config src-tauri\/tauri\.release\.conf\.json/);
  assert.match(workflow, /--bundles nsis --config src-tauri\/tauri\.release\.conf\.json/);
  assert.match(workflow, /\.app\.tar\.gz/);
  assert.doesNotMatch(workflow, /\.nsis\.zip/);
  assert.match(workflow, /\*-setup\.exe/);
  const prepare = workflow.slice(workflow.indexOf('  prepare:'), workflow.indexOf('  publish:'));
  const writeAt = prepare.indexOf('node scripts/latest-json.mjs --assets release-assets --tag');
  const verifyAt = prepare.indexOf('node scripts/latest-json.mjs --assets release-assets --verify');
  const sumsAt = prepare.indexOf('node scripts/sha256sums.mjs release-assets');
  assert.ok(writeAt >= 0 && verifyAt > writeAt && sumsAt > verifyAt);
  const publish = workflow.slice(workflow.indexOf('  publish:'));
  const publishVerify = publish.indexOf('node scripts/latest-json.mjs --assets release-assets --verify');
  const create = publish.indexOf('gh release create');
  assert.ok(publishVerify >= 0 && create > publishVerify);
  assert.doesNotMatch(workflow, /\*\.key/);
  const releaseConf = JSON.parse(readFileSync(join(repoRoot, 'src-tauri', 'tauri.release.conf.json'), 'utf8'));
  assert.equal(releaseConf.bundle.createUpdaterArtifacts, true);
  const mainConf = JSON.parse(readFileSync(join(repoRoot, 'src-tauri', 'tauri.conf.json'), 'utf8'));
  // The placeholder before the owner's key is in, a readable public key after.
  if (mainConf.plugins.updater.pubkey !== PLACEHOLDER) {
    assert.deepEqual(checkUpdateKey(repoRoot), { ok: true, reason: '' });
  }
  assert.deepEqual(mainConf.plugins.updater.endpoints, ['https://github.com/daydreamingprince/ligpit/releases/latest/download/latest.json']);
  assert.equal(mainConf.plugins.updater.requireSignedVersion, true);
  assert.equal(mainConf.plugins.updater.windows.installMode, 'passive');
  assert.equal(mainConf.bundle.createUpdaterArtifacts, undefined);
  const trialConf = JSON.parse(readFileSync(join(repoRoot, 'src-tauri', 'tauri.trial.conf.json'), 'utf8'));
  assert.equal(trialConf.identifier, 'app.ligpit.desktop.trial');
  assert.equal(trialConf.bundle, undefined);
  const ci = readFileSync(join(repoRoot, '.github', 'workflows', 'ci.yml'), 'utf8');
  assert.doesNotMatch(ci, /TAURI_SIGNING_PRIVATE_KEY/);
  assert.match(ci, /npm run tauri build -- --bundles app/);
});


function signerCli() {
  return join(repoRoot, 'node_modules', '@tauri-apps', 'cli', 'tauri.js');
}

function makeThrowawayKey(dir) {
  const key = join(dir, 'throwaway.key');
  const generated = spawnSync(process.execPath, [
    signerCli(), 'signer', 'generate', '--write-keys', key,
    '--password', 'invented-pass', '--force', '--ci',
  ], { encoding: 'utf8' });
  assert.equal(generated.status, 0, generated.stderr);
  return { key, public: readFileSync(`${key}.pub`, 'utf8').trim() };
}

function signWith(key, file, version) {
  const signed = spawnSync(process.execPath, [
    signerCli(), 'signer', 'sign', '--private-key-path', key,
    '--password', 'invented-pass', '--app-version', version, file,
  ], { encoding: 'utf8' });
  assert.equal(signed.status, 0, signed.stderr);
  return readFileSync(`${file}.sig`, 'utf8').trim();
}

test('latest.json carries each updater file size and verify refuses a size that does not match', () => {
  withRelease((dir) => {
    const manifest = buildLatestJson({ assetsDir: dir, version: '0.2.0', date: '2026-12-25T12:00:00Z', notes });
    const macFile = join(dir, 'Ligpit.app.tar.gz');
    const winFile = join(dir, 'Ligpit_0.2.0_x64-setup.exe');
    assert.equal(manifest.platforms['darwin-aarch64'].size, statSync(macFile).size);
    assert.equal(manifest.platforms['windows-x86_64'].size, statSync(winFile).size);
    const wrong = structuredClone(manifest);
    wrong.platforms['darwin-aarch64'].size += 1;
    assert.throws(() => verifyLatestJson(wrong, dir, { version: '0.2.0' }), /size/);
  });
});

test('refuses a signature made for another file even when the version is right', () => {
  withRelease((dir) => {
    const mac = join(dir, 'Ligpit.app.tar.gz');
    writeFileSync(`${mac}.sig`, fakeSignature('0.2.0', 'Another_0.2.0_aarch64.app.tar.gz'));
    assert.throws(
      () => buildLatestJson({ assetsDir: dir, version: '0.2.0', date: '2026-12-25T12:00:00Z', notes }),
      /another file|different file|file name|does not match/i,
    );
  });
});

test('checks signatures against the app public key and refuses a changed file or key', () => {
  const work = mkdtempSync(join(tmpdir(), 'ligpit-latest-crypto-'));
  try {
    const { key, public: publicKey } = makeThrowawayKey(work);
    const mac = join(work, 'Ligpit.app.tar.gz');
    const win = join(work, 'Ligpit_0.2.0_x64-setup.exe');
    writeFileSync(mac, 'mac package bytes');
    writeFileSync(win, 'windows package bytes');
    signWith(key, mac, '0.2.0');
    signWith(key, win, '0.2.0');
    const manifest = buildLatestJson({
      assetsDir: work, version: '0.2.0', date: '2026-12-25T12:00:00Z', notes, pubkey: publicKey,
    });
    assert.equal(verifyLatestJson(manifest, work, { version: '0.2.0', pubkey: publicKey }), true);

    // The signature no longer matches a changed file.
    writeFileSync(mac, 'mac package bytes changed');
    assert.throws(
      () => verifyLatestJson(manifest, work, { version: '0.2.0', pubkey: publicKey }),
      /signature|size/i,
    );
    writeFileSync(mac, 'mac package bytes');
    assert.equal(verifyLatestJson(manifest, work, { version: '0.2.0', pubkey: publicKey }), true);

    // A key made for another signing key refuses.
    const other = makeThrowawayKey(mkdtempSync(join(work, 'other-')));
    assert.throws(
      () => verifyLatestJson(manifest, work, { version: '0.2.0', pubkey: other.public }),
      /key|signature/i,
    );

    // Swapping the two signatures is refused too, even with the matching key.
    const macSig = readFileSync(`${mac}.sig`, 'utf8').trim();
    const winSig = readFileSync(`${win}.sig`, 'utf8').trim();
    writeFileSync(`${mac}.sig`, winSig);
    writeFileSync(`${win}.sig`, macSig);
    assert.throws(
      () => buildLatestJson({ assetsDir: work, version: '0.2.0', date: '2026-12-25T12:00:00Z', notes, pubkey: publicKey }),
      /another file|different file|file name|does not match|signature/i,
    );
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test('refuses updater archives with an unexpected name', () => {
  const dir = mkdtempSync(join(tmpdir(), 'ligpit-latest-names-'));
  try {
    writeFileSync(join(dir, 'Other_0.2.0_aarch64.app.tar.gz'), 'mac package');
    writeFileSync(join(dir, 'Other_0.2.0_aarch64.app.tar.gz.sig'), fakeSignature('0.2.0', 'Other_0.2.0_aarch64.app.tar.gz'));
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe'), 'windows package');
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe.sig'), fakeSignature('0.2.0', 'Ligpit_0.2.0_x64-setup.exe'));
    assert.throws(
      () => buildLatestJson({ assetsDir: dir, version: '0.2.0', date: '2026-12-25T12:00:00Z', notes }),
      /expected Ligpit\.app\.tar\.gz|file name/i,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('CLI verifies signatures with the public key config and checks the tag', () => {
  const work = mkdtempSync(join(tmpdir(), 'ligpit-latest-cli-key-'));
  try {
    const { key, public: publicKey } = makeThrowawayKey(work);
    const notesFile = join(work, 'notes.md');
    const out = join(work, 'latest.json');
    writeFileSync(notesFile, notes);
    const mac = join(work, 'Ligpit.app.tar.gz');
    const win = join(work, 'Ligpit_0.2.0_x64-setup.exe');
    writeFileSync(mac, 'mac package bytes');
    writeFileSync(win, 'windows package bytes');
    signWith(key, mac, '0.2.0');
    signWith(key, win, '0.2.0');
    const config = join(work, 'tauri.conf.json');
    writeFileSync(config, JSON.stringify({ version: '0.2.0', plugins: { updater: { pubkey: publicKey } } }));
    const script = join(repoRoot, 'scripts', 'latest-json.mjs');
    const write = spawnSync(process.execPath, [
      script, '--assets', work, '--tag', 'v0.2.0', '--notes', notesFile,
      '--date', '2026-12-25T12:00:00Z', '--out', out, '--pubkey-file', config,
    ], { encoding: 'utf8' });
    assert.equal(write.status, 0, write.stderr);
    const check = spawnSync(process.execPath, [
      script, '--assets', work, '--verify', '--out', out, '--tag', 'v0.2.0', '--pubkey-file', config,
    ], { encoding: 'utf8' });
    assert.equal(check.status, 0, check.stderr);
    const wrongTag = spawnSync(process.execPath, [
      script, '--assets', work, '--verify', '--out', out, '--tag', 'v0.3.0', '--pubkey-file', config,
    ], { encoding: 'utf8' });
    assert.notEqual(wrongTag.status, 0);
    assert.match(wrongTag.stderr, /tag|version/i);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test('checkUpdateKey refuses malformed public keys and the release config runs it before building', () => {
  const work = mkdtempSync(join(tmpdir(), 'ligpit-update-key-'));
  try {
    mkdirSync(join(work, 'src-tauri'), { recursive: true });
    const writeKey = (key) => writeFileSync(join(work, 'src-tauri', 'tauri.conf.json'), JSON.stringify({ plugins: { updater: { pubkey: key } } }));
    const commentOnly = Buffer.from('untrusted comment: minisign public key: 1234\n').toString('base64');
    for (const bad of ['', PLACEHOLDER, commentOnly, Buffer.from('not a key\n').toString('base64')]) {
      writeKey(bad);
      const result = checkUpdateKey(work);
      assert.equal(result.ok, false, `key ${JSON.stringify(bad)} should fail`);
    }
    writeKey(Buffer.from('untrusted comment: minisign public key: 1234\nnot-base64-not-42-bytes\n').toString('base64'));
    assert.equal(checkUpdateKey(work).ok, false);
    const fixture = withReleaseFixtureKey(work);
    writeKey(fixture);
    assert.equal(checkUpdateKey(work).ok, true);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
  const releaseConfig = JSON.parse(readFileSync(join(repoRoot, 'src-tauri', 'tauri.release.conf.json'), 'utf8'));
  assert.match(
    releaseConfig.build?.beforeBuildCommand ?? '',
    /node scripts\/check-update-key\.mjs/,
    'a release build must run the public key check before building',
  );
});

function withReleaseFixtureKey(dir) {
  const { key } = makeThrowawayKey(dir);
  return readFileSync(`${key}.pub`, 'utf8').trim();
}

test('release workflow verifies signatures with the public key before any release upload and keeps the tag', () => {
  const script = readFileSync(join(repoRoot, '.github', 'workflows', 'release.yml'), 'utf8');
  assert.match(script, /scripts\/verify-update-signature\.mjs/);
  assert.match(script, /--pubkey-file src-tauri\/tauri\.conf\.json/);
  assert.match(script, /--verify --tag "\$RELEASE_TAG" --out release-assets\/latest\.json/);
  assert.match(script, /name: ligpit-release-notes/);
  const publish = script.slice(script.indexOf('  publish:'));
  assert.match(publish, /actions\/checkout@/);
});

test('release asset list checker refuses a missing, renamed or extra release file', async () => {
  const { checkReleaseFiles, expectedReleaseFiles } = await import('./check-release-files.mjs');
  const dir = mkdtempSync(join(tmpdir(), 'ligpit-release-files-'));
  try {
    for (const name of expectedReleaseFiles('0.2.0', 'final')) writeFileSync(join(dir, name), 'x');
    {
      const checked = checkReleaseFiles(dir, '0.2.0', 'final');
      assert.deepEqual(checked.files, expectedReleaseFiles('0.2.0', 'final'));
      assert.equal(checked.ok, true, checked.errors.join('\n'));
    }
    rmSync(join(dir, 'SHA256SUMS.txt'));
    assert.match(checkReleaseFiles(dir, '0.2.0', 'final').errors.join('\n'), /SHA256SUMS\.txt/);
    writeFileSync(join(dir, 'SHA256SUMS.txt'), 'x');
    writeFileSync(join(dir, 'unexpected.txt'), 'x');
    assert.match(checkReleaseFiles(dir, '0.2.0', 'final').errors.join('\n'), /unexpected\.txt/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('macOS and Windows release checks compare installed licenses and notices with the source', () => {
  const macCheck = readFileSync(join(repoRoot, 'scripts', 'check-macos-app.sh'), 'utf8');
  assert.match(macCheck, /check-bundle-licenses\.mjs/);
  const workflow = readFileSync(join(repoRoot, '.github', 'workflows', 'release.yml'), 'utf8');
  assert.match(workflow, /check-bundle-licenses\.mjs/);
});


test('verify-update-signature CLI checks one signed file and refuses changes', () => {
  const work = mkdtempSync(join(tmpdir(), 'ligpit-verify-signature-'));
  try {
    const { key, public: publicKey } = makeThrowawayKey(work);
    const configDir = join(work, 'src-tauri');
    mkdirSync(configDir, { recursive: true });
    const config = join(configDir, 'tauri.conf.json');
    writeFileSync(config, JSON.stringify({ version: '0.2.0', plugins: { updater: { pubkey: publicKey } } }));
    const file = join(work, 'Ligpit_0.2.0_x64-setup.exe');
    writeFileSync(file, 'invented setup bytes');
    signWith(key, file, '0.2.0');
    const script = join(repoRoot, 'scripts', 'verify-update-signature.mjs');
    const ok = spawnSync(process.execPath, [script, '--config', config, '--file', file], { encoding: 'utf8' });
    assert.equal(ok.status, 0, ok.stderr);
    assert.match(ok.stdout, /matches Ligpit_0\.2\.0_x64-setup\.exe/);
    writeFileSync(file, 'invented setup bytes changed');
    const changed = spawnSync(process.execPath, [script, '--config', config, '--file', file], { encoding: 'utf8' });
    assert.notEqual(changed.status, 0);
    assert.match(changed.stderr, /Release stopped: update signature check failed/);
    rmSync(`${file}.sig`);
    const missing = spawnSync(process.execPath, [script, '--config', config, '--file', file], { encoding: 'utf8' });
    assert.notEqual(missing.status, 0);
    assert.match(missing.stderr, /signature is missing/);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test('releasing guide says not to mark a real release pre-release because releases/latest skips it', () => {
  const guide = readFileSync(join(repoRoot, 'docs', 'RELEASING.md'), 'utf8');
  assert.match(guide, /`\/releases\/latest` skips \*\*drafts\*\* and \*\*pre-releases\*\*/);
  assert.match(guide, /leave \*\*Set as a pre-release\*\* unchecked and publish it/);
  assert.match(guide, /0\.1\.0 app has no updater/);
});

const releaseWorkflow = () => readFileSync(join(repoRoot, '.github', 'workflows', 'release.yml'), 'utf8').replace(/\r\n/g, '\n');

test('every release upload takes its files from one folder, so the download is flat', () => {
  // upload-artifact keeps folders below the deepest one the paths share, and
  // the release checks read the downloaded folder without looking below it.
  const uploads = releaseWorkflow().split(/^ {6}- /m).filter((step) => step.includes('actions/upload-artifact@'));
  assert.equal(uploads.length, 4);
  for (const step of uploads) {
    const block = step.match(/^ {10}path: \|\n((?: {12}.*\n)+)/m);
    const single = step.match(/^ {10}path: (?!\|)(.+)$/m);
    const paths = block ? block[1].trim().split('\n').map((line) => line.trim()) : [single[1].trim()];
    const folders = new Set(paths.map((path) => path.slice(0, path.lastIndexOf('/'))));
    assert.equal(folders.size, 1, `${[...folders].join(' and ')} in ${step.split('\n')[0]}`);
  }
});

test('no release job carries the name of a check the release waits for', async () => {
  // Otherwise a failed release or trial run on the tagged commit counts as the
  // newest macos or windows check and stops every later run of that commit.
  const { REQUIRED_CHECKS } = await import('./release-checks.mjs');
  const names = [...releaseWorkflow().matchAll(/^ {4}name: (.+)$/gm)].map((match) => match[1].trim());
  assert.ok(names.length >= 5);
  for (const name of names) assert.ok(!REQUIRED_CHECKS.includes(name), name);
});
