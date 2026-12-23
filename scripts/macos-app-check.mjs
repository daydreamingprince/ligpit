#!/usr/bin/env node
// Starts the built macOS app with a fresh HOME and fresh Vault, waits for the
// real Apple Vision reader to save text on disk, stops it, and verifies no
// process or helper remains. A macOS runner gives no Accessibility or Screen
// Recording permission without extra setup, so this does not click the
// WKWebView or capture the screen; the Windows job drives the window itself.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import {
  chmodSync, closeSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync,
  readFileSync, rmSync, writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';
import {
  makeLog, makeSteps, readOcrRecord, sha256, sleep, waitFor,
} from './real-app-support.mjs';

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const RECEIPT_FIXTURE = join(REPO_ROOT, 'src-tauri', 'tests', 'fixtures', 'receipt.png');
const TOTAL_BUDGET_MS = 60_000;
const STEP_TIMEOUT_MS = 45_000;

const appArg = process.argv[2];
const artifactArg = process.argv[3];
if (!appArg) {
  console.error('usage: node scripts/macos-app-check.mjs <Ligpit.app> <artifact-dir>');
  process.exit(2);
}
const APP = resolve(appArg);
const EXE = join(APP, 'Contents', 'MacOS', 'ligpit');
const ARTIFACTS = artifactArg ? resolve(artifactArg) : join(tmpdir(), 'ligpit-macos-app-artifacts');
mkdirSync(ARTIFACTS, { recursive: true });
const { log } = makeLog(ARTIFACTS);
const FAILURES = [];
const startedAt = Date.now();
const work = mkdtempSync(join('/tmp', 'ligpit-mac-check-'));
const home = join(work, 'home');
const vault = join(work, 'Vault Café With Spaces');
const inbox = join(vault, 'Inbox');
const appData = join(home, 'Library', 'Application Support', 'app.ligpit.desktop');
const appLogPath = join(ARTIFACTS, 'mac-app.log');
let child = null;
let closed = false;

function walkFiles(root) {
  const out = [];
  const visit = (dir) => {
    let entries;
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) visit(full);
      else if (entry.isFile()) out.push(full);
    }
  };
  visit(root);
  return out.sort();
}

function assertNoPartials(root) {
  for (const file of walkFiles(root)) {
    const name = file.split('/').at(-1) ?? '';
    assert.ok(!name.includes('.ligpit-partial-'), `leftover partial file: ${file}`);
    assert.ok(!name.startsWith('.ligpit-tmp-'), `leftover temporary file: ${file}`);
  }
}

function processLines() {
  const result = spawnSync('ps', ['-axo', 'pid=,ppid=,command='], { encoding: 'utf8' });
  if (result.error || result.status !== 0) throw new Error(`could not list processes: ${result.stderr || result.error}`);
  return result.stdout.split(/\r?\n/).filter(Boolean).map((line) => {
    const match = /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(line);
    return match ? { pid: Number(match[1]), parent: Number(match[2]), command: match[3] } : null;
  }).filter(Boolean);
}

function appProcesses() {
  const needle = `${APP}/Contents/MacOS/ligpit`;
  return processLines().filter((item) => item.pid !== process.pid && item.command.includes(needle));
}

function writeArtifact(name, content) {
  writeFileSync(join(ARTIFACTS, name), content);
}

async function closeApp(label) {
  if (!child) return;
  if (child.exitCode !== null || child.signalCode !== null) {
    log(`[${label}] already exited code=${child.exitCode} signal=${child.signalCode}`);
    return;
  }
  log(`[${label}] sending SIGTERM (the runner has no Accessibility permission to close the window)`);
  child.kill('SIGTERM');
  const exited = await new Promise((resolveExit) => {
    let done = false;
    const finish = (value) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      resolveExit(value);
    };
    const timer = setTimeout(() => finish(false), 10_000);
    child.once('exit', () => finish(true));
  });
  if (!exited) {
    log(`[${label}] app did not exit within 10 s after SIGTERM; killing it`);
    child.kill('SIGKILL');
    await sleep(1000);
    throw new Error('macOS app did not stop after SIGTERM');
  }
  closed = true;
  log(`[${label}] app exited code=${child.exitCode} signal=${child.signalCode}`);
  try {
    await waitFor(`no ligpit or OCR helper process after ${label}`, 7000, () => appProcesses().length === 0, 400);
    log(`[${label}] no leftover process`);
  } catch (error) {
    const left = appProcesses();
    log(`[${label}] leftover processes: ${JSON.stringify(left, null, 2)}`);
    writeArtifact(`FAIL-leftover-${label}.json`, JSON.stringify(left, null, 2));
    for (const item of left) {
      try {
        process.kill(item.pid, 'SIGKILL');
      } catch {
        // best effort
      }
    }
    throw error;
  }
}

async function startApp(label) {
  const fd = openSync(appLogPath, 'a');
  child = spawn(EXE, [], {
    env: { ...process.env, HOME: home },
    stdio: ['ignore', fd, fd],
  });
  closeSync(fd);
  closed = false;
  log(`[${label}] started built app pid=${child.pid} with HOME=${home}`);
  child.on('exit', (code, signal) => log(`[${label}] process exited code=${code} signal=${signal}`));
  await sleep(1200);
  if (child.exitCode !== null) {
    let appLog = '';
    try {
      appLog = readFileSync(appLogPath, 'utf8');
    } catch {
      // no log
    }
    throw new Error(`macOS app exited early with code ${child.exitCode}.\n${appLog}`);
  }
  return child;
}

async function main() {
  log(`macOS app check starting for ${APP}`);
  log(`artifacts: ${ARTIFACTS}`);
  log(`work folder: ${work}, fresh HOME: ${home}, Vault: ${vault}`);
  const budgetAt = Date.now() + TOTAL_BUDGET_MS;
  assert.ok(existsSync(EXE), `built app executable not found at ${EXE}`);
  assert.ok(process.platform === 'darwin', 'this check only runs on macOS');

  mkdirSync(inbox, { recursive: true });
  mkdirSync(appData, { recursive: true });
  chmodSync(appData, 0o700);
  const receiptBytes = readFileSync(RECEIPT_FIXTURE);
  const receiptHash = sha256(receiptBytes);
  const receiptPath = join(inbox, 'receipt.png');
  copyFileSync(RECEIPT_FIXTURE, receiptPath);
  writeFileSync(
    join(appData, 'settings.json'),
    `${JSON.stringify({ vault_path: vault, mute: true }, null, 2)}\n`,
    'utf8',
  );
  chmodSync(join(appData, 'settings.json'), 0o600);
  log(`seeded Vault at ${vault} with invented receipt.png sha ${receiptHash.slice(0, 12)}`);

  const steps = makeSteps({ log, artifactDir: ARTIFACTS, page: null, timeoutMs: STEP_TIMEOUT_MS });

  await steps.step('start the built macOS app', async () => {
    const started = Date.now();
    await startApp('mac-start');
    log(`macOS app stayed alive for the first check (${Date.now() - started} ms)`);
    writeArtifact('mac-start-state.txt', `pid=${child.pid}\nHOME=${home}\nVault=${vault}\n`);
  });

  await steps.step('the real Apple Vision reader reads the receipt picture', async () => {
    const record = await waitFor('Apple Vision OCR record for receipt.png', 35_000, () => {
      const found = readOcrRecord(vault, receiptHash);
      return found && found.state === 'done' ? found : null;
    }, 300);
    log(`macOS reader: engine=${record.engine} state=${record.state} chars=${record.text.length}`);
    writeArtifact('mac-reader-text.txt', record.raw);
    assert.match(record.engine ?? '', /vision/i, 'the receipt picture should be read by the Apple Vision reader');
    const lower = record.text.toLowerCase();
    for (const token of ['maple', 'coffee', 'total', '11.75']) {
      assert.ok(lower.includes(token), `Apple Vision text should contain ${token}; got: ${record.text}`);
    }
    assert.ok(readFileSync(receiptPath).equals(receiptBytes), 'receipt.png bytes should be unchanged');
    assertNoPartials(vault);
    writeArtifact('mac-vault-files.txt', `${walkFiles(vault).map((file) => relative(vault, file)).join('\n')}\n`);
  });

  await steps.step('stop the app cleanly and leave no helper process', async () => {
    await closeApp('mac-stop');
    writeArtifact('mac-after-stop.txt', `ocr record still readable: ${readOcrRecord(vault, receiptHash)?.state ?? 'missing'}\n`);
    assert.equal(readOcrRecord(vault, receiptHash)?.state, 'done');
  });

  await steps.step('start again on the same Vault and stop cleanly', async () => {
    if (Date.now() > budgetAt - 3000) throw new Error('macOS check budget ran out before the restart');
    await startApp('mac-restart');
    await sleep(1500);
    assert.equal(readOcrRecord(vault, receiptHash)?.state, 'done');
    await closeApp('mac-restart-stop');
    assertNoPartials(vault);
  });
}

let fatal = null;
try {
  await main();
} catch (error) {
  fatal = error;
  log(`FATAL: ${error?.stack ?? error}`);
}

if (child && !closed && child.exitCode === null && child.signalCode === null) {
  try {
    child.kill('SIGKILL');
  } catch {
    // already gone
  }
}
try {
  const left = appProcesses();
  if (left.length) {
    FAILURES.push({ name: 'final leftovers', error: new Error(`leftover processes: ${JSON.stringify(left)}`) });
    for (const item of left) {
      try {
        process.kill(item.pid, 'SIGKILL');
      } catch {
        // best effort
      }
    }
  }
} catch (error) {
  FAILURES.push({ name: 'final process check', error });
}

try {
  rmSync(work, { recursive: true, force: true, maxRetries: 2, retryDelay: 100 });
} catch (error) {
  log(`could not remove temp work folder: ${error.message}`);
}

if (fatal) FAILURES.push({ name: 'fatal', error: fatal });
if (FAILURES.length) {
  log(`RESULT: FAIL (${FAILURES.length} problem(s))`);
  for (const failure of FAILURES) log(`  FAILED ${failure.name}: ${failure.error?.message ?? failure.error}`);
  writeArtifact('summary.txt', `FAIL ${FAILURES.length} problem(s)\n${FAILURES.map((f) => `${f.name}: ${f.error?.message ?? f.error}`).join('\n')}\n`);
} else {
  log(`RESULT: PASS in ${((Date.now() - startedAt) / 1000).toFixed(1)} s`);
  writeArtifact('summary.txt', `PASS in ${((Date.now() - startedAt) / 1000).toFixed(1)} s\n`);
}
process.exit(FAILURES.length ? 1 : 0);
