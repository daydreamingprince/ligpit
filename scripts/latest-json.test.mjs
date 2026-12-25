import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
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

function fakeSignature(version = '0.2.0') {
  const text = [
    'untrusted comment: signature from tauri secret key',
    'UlVUAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==',
    `trusted comment: timestamp:1790000000\tfile:package\tversion:${version}`,
    'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==',
    '',
  ].join('\n');
  return Buffer.from(text, 'utf8').toString('base64');
}

function withRelease(run, options = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'ligpit-latest-json-'));
  try {
    const version = options.version ?? '0.2.0';
    writeFileSync(join(dir, 'Ligpit_0.2.0_aarch64.app.tar.gz'), 'mac package');
    writeFileSync(join(dir, 'Ligpit_0.2.0_aarch64.app.tar.gz.sig'), fakeSignature(options.macVersion ?? version));
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe'), 'windows package');
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe.sig'), fakeSignature(options.winVersion ?? version));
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
      'https://github.com/daydreamingprince/ligpit/releases/download/v0.2.0/Ligpit_0.2.0_aarch64.app.tar.gz',
    );
    assert.equal(
      manifest.platforms['windows-x86_64'].url,
      'https://github.com/daydreamingprince/ligpit/releases/download/v0.2.0/Ligpit_0.2.0_x64-setup.exe',
    );
    assert.equal(manifest.platforms['darwin-aarch64'].signature, fakeSignature());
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
    rmSync(join(dir, 'Ligpit_0.2.0_aarch64.app.tar.gz'));
    assert.throws(() => verifyLatestJson(manifest, dir, { version: '0.2.0' }), /missing|expected one/);
  });
});

test('uses the signed Windows setup exe and does not use a legacy nsis zip', () => {
  withRelease((dir) => {
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.nsis.zip'), 'legacy zip');
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.nsis.zip.sig'), fakeSignature());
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
    writeFileSync(join(dir, 'Ligpit_0.2.0_aarch64.app.tar.gz'), 'mac package');
    writeFileSync(join(dir, 'Ligpit_0.2.0_aarch64.app.tar.gz.sig'), fakeSignature());
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe'), 'windows package');
    writeFileSync(join(dir, 'Ligpit_0.2.0_x64-setup.exe.sig'), fakeSignature());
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

test('the checked-in updater public key is the agreed placeholder until the owner sets it', () => {
  assert.equal(configuredPublicKey(repoRoot), PLACEHOLDER);
  const result = checkUpdateKey(repoRoot);
  assert.equal(result.ok, false);
  assert.match(result.reason, /LIGPIT_UPDATE_PUBLIC_KEY_NOT_SET/);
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
  assert.equal(mainConf.plugins.updater.pubkey, PLACEHOLDER);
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
