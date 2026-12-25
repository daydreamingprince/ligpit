import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const script = join(repoRoot, 'scripts', 'try-update.sh');

function plist(version) {
  return `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>app.ligpit.desktop.trial</string>
<key>CFBundleExecutable</key><string>ligpit</string>
<key>CFBundleShortVersionString</key><string>${version}</string>
</dict></plist>
`;
}

function fakeApp(root, version, extra) {
  const app = join(root, 'Ligpit.app');
  mkdirSync(join(app, 'Contents', 'MacOS'), { recursive: true });
  writeFileSync(join(app, 'Contents', 'Info.plist'), plist(version));
  writeFileSync(join(app, 'Contents', 'MacOS', 'ligpit'), extra);
  chmodSync(join(app, 'Contents', 'MacOS', 'ligpit'), 0o755);
  return app;
}

test('try-update refuses installed and non-trial apps and builds nothing', () => {
  const text = readFileSync(script, 'utf8');
  assert.match(text, /refusing \/Applications\/Ligpit\.app/);
  assert.match(text, /app\.ligpit\.desktop\.trial/);
  assert.match(text, /LIGPIT_UPDATE_TRIAL_BUILD/);
  assert.match(text, /mktemp -d/);
  assert.match(text, /HOME="\$TRIAL_HOME"/);
  assert.doesNotMatch(text, /\b(cargo|npm)\b[^\n]*\bbuild\b/);
  assert.doesNotMatch(text, /\btauri\b[^\n]*\bbuild\b/);
});

test('try-update serves and signs the newer app to an isolated trial copy', { skip: process.platform !== 'darwin' }, () => {
  const work = mkdtempSync(join(tmpdir(), 'ligpit-try-update-test-'));
  try {
    const workOld = mkdtempSync(join(tmpdir(), 'ligpit-try-old-'));
    const workNew = mkdtempSync(join(tmpdir(), 'ligpit-try-new-'));
    try {
      const log = join(work, 'log');
      mkdirSync(log);
      const fakeOld = `#!/bin/sh
# LIGPIT_UPDATE_TRIAL_BUILD is only a marker for this test app.
set -eu
out="$TRY_UPDATE_TEST_LOG"
{
  echo "HOME=$HOME"
  echo "TMPDIR=$TMPDIR"
  echo "APP_PATH=$0"
  echo "APP_REAL=$(cd "$(dirname "$0")" && pwd -P)/$(basename "$0")"
  echo "ENDPOINT=$LIGPIT_UPDATE_TRIAL_ENDPOINT"
  echo "PUBKEY=$LIGPIT_UPDATE_TRIAL_PUBLIC_KEY"
} > "$out/env.txt"
cp "$HOME/Library/Application Support/app.ligpit.desktop.trial/settings.json" "$out/settings.json"
node -e '
const fs = require("fs");
const http = require("http");
const log = process.env.TRY_UPDATE_TEST_LOG;
const get = (url, done) => http.get(url, (res) => {
  const parts = [];
  res.on("data", (part) => parts.push(part));
  res.on("end", () => done(res.statusCode, Buffer.concat(parts)));
});
get(process.env.LIGPIT_UPDATE_TRIAL_ENDPOINT, (code, body) => {
  if (code !== 200) process.exit(3);
  fs.writeFileSync(log + "/latest.json", body);
  const url = JSON.parse(body.toString("utf8")).platforms["darwin-aarch64"].url;
  get(url, (code2, pkg) => {
    if (code2 !== 200) process.exit(4);
    fs.writeFileSync(log + "/package.tar.gz", pkg);
  });
});
'
`;
      const oldApp = fakeApp(workOld, '0.1.0', fakeOld);
      const newApp = fakeApp(workNew, '0.2.0', '#!/bin/sh\n# LIGPIT_UPDATE_TRIAL_BUILD\nexit 0\n');
      const oldBefore = readFileSync(join(oldApp, 'Contents', 'Info.plist'));
      const newBefore = readFileSync(join(newApp, 'Contents', 'Info.plist'));

      const key = join(work, 'throwaway.key');
      const signer = join(repoRoot, 'node_modules', '@tauri-apps', 'cli', 'tauri.js');
      const generated = spawnSync(process.execPath, [signer, 'signer', 'generate', '--write-keys', key, '--password', 'invented-trial-pass', '--force', '--ci'], { encoding: 'utf8' });
      assert.equal(generated.status, 0, generated.stderr);
      const publicKey = readFileSync(`${key}.pub`, 'utf8').trim();

      const run = spawnSync('bash', [script, oldApp, newApp, key, 'invented-trial-pass'], {
        encoding: 'utf8',
        timeout: 30000,
        env: { ...process.env, TRY_UPDATE_TEST_LOG: log },
      });
      assert.equal(run.status, 0, `stdout:\n${run.stdout}\nstderr:\n${run.stderr}`);
      assert.match(run.stdout, /newer Ligpit 0\.2\.0/);

      const envText = readFileSync(join(log, 'env.txt'), 'utf8');
      const env = Object.fromEntries(envText.trim().split('\n').map((line) => {
        const at = line.indexOf('=');
        return [line.slice(0, at), line.slice(at + 1)];
      }));
      assert.notEqual(env.HOME, homedir());
      assert.ok(env.HOME.startsWith('/private/tmp/') || env.HOME.startsWith('/tmp/') || env.HOME.startsWith(tmpdir()) || env.HOME.startsWith('/var/folders/'));
      assert.equal(existsSync(env.HOME), false);
      assert.equal(env.TMPDIR, `${dirname(env.HOME)}/tmp`);
      assert.match(env.APP_PATH, /\/trial\/Ligpit\.app\/Contents\/MacOS\/ligpit$/);
      assert.equal(env.APP_PATH, env.APP_REAL);
      assert.ok(Buffer.byteLength(join(env.TMPDIR, `ligpit-${process.getuid()}-si.sock`)) <= 103);
      assert.notEqual(env.TMPDIR, process.env.TMPDIR);
      assert.match(env.ENDPOINT, /^http:\/\/127\.0\.0\.1:\d+\/latest\.json$/);
      assert.equal(env.PUBKEY, publicKey);

      const settings = JSON.parse(readFileSync(join(log, 'settings.json'), 'utf8'));
      assert.equal(settings.vault_path, `${dirname(env.HOME)}/Vault`);
      assert.ok(!settings.vault_path.startsWith(homedir()));
      assert.equal(settings.updates_checking, false);

      const manifest = JSON.parse(readFileSync(join(log, 'latest.json'), 'utf8'));
      assert.equal(manifest.version, '0.2.0');
      assert.match(manifest.notes, /plain text/);
      const entry = manifest.platforms['darwin-aarch64'];
      assert.match(entry.url, /^http:\/\/127\.0\.0\.1:\d+\/Ligpit_0\.2\.0_aarch64\.app\.tar\.gz$/);
      assert.ok(entry.signature.length > 100);
      assert.equal(readFileSync(join(log, 'package.tar.gz')).length > 100, true);
      const listing = spawnSync('tar', ['-tzf', join(log, 'package.tar.gz')], { encoding: 'utf8' });
      assert.equal(listing.status, 0, listing.stderr);
      assert.match(listing.stdout, /Ligpit\.app\/Contents\/Info\.plist/);

      assert.deepEqual(readFileSync(join(oldApp, 'Contents', 'Info.plist')), oldBefore);
      assert.deepEqual(readFileSync(join(newApp, 'Contents', 'Info.plist')), newBefore);
    } finally {
      rmSync(workOld, { recursive: true, force: true });
      rmSync(workNew, { recursive: true, force: true });
    }
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test('try-update keeps insecure http and checking-on in the trial copy only', { skip: process.platform !== 'darwin' }, () => {
  const trial = JSON.parse(readFileSync(join(repoRoot, 'src-tauri', 'tauri.trial.conf.json'), 'utf8'));
  assert.equal(trial.plugins.updater.dangerousInsecureTransportProtocol, true);
  for (const file of ['src-tauri/tauri.conf.json', 'src-tauri/tauri.release.conf.json', '.github/workflows/release.yml']) {
    const text = readFileSync(join(repoRoot, file), 'utf8');
    assert.doesNotMatch(text, /dangerousInsecureTransportProtocol|dangerous-insecure-transport-protocol|dangerous_insecure_transport_protocol/i, file);
  }

  const work = mkdtempSync(join(tmpdir(), 'ligpit-try-checking-'));
  const workOld = mkdtempSync(join(tmpdir(), 'ligpit-try-checking-old-'));
  const workNew = mkdtempSync(join(tmpdir(), 'ligpit-try-checking-new-'));
  try {
    const log = join(work, 'log');
    mkdirSync(log);
    const fakeOld = `#!/bin/sh
# LIGPIT_UPDATE_TRIAL_BUILD is only a marker for this test app.
set -eu
cp "$HOME/Library/Application Support/app.ligpit.desktop.trial/settings.json" "$TRY_UPDATE_TEST_LOG/settings.json"
`;
    const oldApp = fakeApp(workOld, '0.1.0', fakeOld);
    const newApp = fakeApp(workNew, '0.2.0', '#!/bin/sh\n# LIGPIT_UPDATE_TRIAL_BUILD\nexit 0\n');
    const key = join(work, 'throwaway.key');
    const signer = join(repoRoot, 'node_modules', '@tauri-apps', 'cli', 'tauri.js');
    const generated = spawnSync(process.execPath, [signer, 'signer', 'generate', '--write-keys', key, '--password', 'invented-trial-pass', '--force', '--ci'], { encoding: 'utf8' });
    assert.equal(generated.status, 0, generated.stderr);
    const run = spawnSync('bash', [script, '--checking-on', oldApp, newApp, key, 'invented-trial-pass'], {
      encoding: 'utf8',
      timeout: 30000,
      env: { ...process.env, TRY_UPDATE_TEST_LOG: log },
    });
    assert.equal(run.status, 0, `stdout:\n${run.stdout}\nstderr:\n${run.stderr}`);
    const settings = JSON.parse(readFileSync(join(log, 'settings.json'), 'utf8'));
    assert.equal(settings.updates_checking, true);
    assert.equal(settings.updates_asked, true);
  } finally {
    rmSync(work, { recursive: true, force: true });
    rmSync(workOld, { recursive: true, force: true });
    rmSync(workNew, { recursive: true, force: true });
  }
});

