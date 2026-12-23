#!/usr/bin/env node
// Runs the installed Windows app through its real WebView2 window.
//
// The window is reached with the documented WebView2 environment variable
// WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=<port> and
// Playwright's connectOverCDP, which is already the pinned browser-test client.
// The app itself gains no port, flag or dependency. tauri-driver was not used:
// it would add another installed Cargo tool and an msedgedriver that must
// exactly match the runner's WebView2 version.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { closeSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';
import { chromium, expect } from '@playwright/test';
import {
  readingTestPng, singlePageReceiptPdf, twoPageReceiptPdf,
} from './real-app-fixtures.mjs';
import {
  capturePage, makeLog, makeSteps, readOcrRecord, safeName, sha256, sha256File, sleep, waitFor,
} from './real-app-support.mjs';

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const HELPER = join(REPO_ROOT, 'scripts', 'windows-app-helper.ps1');
const RECEIPT_FIXTURE = join(REPO_ROOT, 'src-tauri', 'tests', 'fixtures', 'receipt.png');
const PWSH = process.env.LIGPIT_PWSH || 'pwsh';
const TOTAL_BUDGET_MS = 175_000;
const STEP_TIMEOUT_MS = 35_000;

const startedAt = Date.now();
const deadlineAt = startedAt + TOTAL_BUDGET_MS;

const exeArg = process.argv[2];
const artifactArg = process.argv[3];
if (!exeArg) {
  console.error('usage: node scripts/windows-app-check.mjs <installed-exe> <artifact-dir>');
  process.exit(2);
}
const EXE = resolve(exeArg);
const INSTALL_DIR = dirname(EXE);
const ARTIFACTS = artifactArg ? resolve(artifactArg) : join(os.tmpdir(), 'ligpit-windows-app-artifacts');
mkdirSync(ARTIFACTS, { recursive: true });
const { log, path: LOG_PATH } = makeLog(ARTIFACTS);
const FAILURES = [];
const LAUNCHED_PIDS = new Set();
const WORK_ROOT = mkdtempSync(join(process.env.RUNNER_TEMP || os.tmpdir(), 'ligpit-windows-real-'));
const DOCUMENTS_STATE = join(WORK_ROOT, 'documents-original.json');
let documentsChanged = false;

function ps(action, ...args) {
  const result = spawnSync(
    PWSH,
    ['-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', HELPER, action, ...args.map(String)],
    { encoding: 'utf8', windowsHide: true, timeout: 30_000 },
  );
  if (result.error) throw new Error(`PowerShell helper ${action} could not start: ${result.error.message}`);
  if (result.status !== 0) {
    throw new Error(`PowerShell helper ${action} exited ${result.status}: ${(result.stderr || result.stdout || '').trim()}`);
  }
  return (result.stdout || '').replace(/^\uFEFF/, '').trim();
}

function psJson(action, ...args) {
  const text = ps(action, ...args);
  try {
    return JSON.parse(text);
  } catch {
    throw new Error(`PowerShell helper ${action} returned non-JSON: ${JSON.stringify(text.slice(0, 500))}`);
  }
}

function writeArtifact(name, content) {
  writeFileSync(join(ARTIFACTS, name), content);
}

function asArray(value) {
  if (Array.isArray(value)) return value;
  return value == null ? [] : [value];
}

function removeQuietly(target) {
  try {
    rmSync(target, { recursive: true, force: true, maxRetries: 3, retryDelay: 100 });
  } catch (error) {
    log(`rmSync could not remove ${target}: ${error.message}`);
    try {
      ps('remove-tree', target);
    } catch (helperError) {
      log(`helper could not remove ${target}: ${helperError.message}`);
    }
  }
}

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

function shaOrNull(file) {
  try {
    return sha256File(file);
  } catch {
    return null;
  }
}

function filesWithHash(root, hash) {
  return walkFiles(root).filter((file) => shaOrNull(file) === hash);
}

function assertNoPartials(root) {
  for (const file of walkFiles(root)) {
    const name = path.basename(file);
    assert.ok(!name.includes('.ligpit-partial-'), `leftover partial file: ${file}`);
    assert.ok(!name.startsWith('.ligpit-tmp-'), `leftover temporary file: ${file}`);
  }
}

function samePath(left, right) {
  const norm = (value) => path.resolve(value).replace(/[\\/]+$/, '').toLowerCase();
  return norm(left) === norm(right);
}

function assertFileBytes(file, bytes, what) {
  assert.ok(existsSync(file), `${what} should exist at ${file}`);
  const actual = readFileSync(file);
  assert.equal(actual.length, bytes.length, `${what} byte length`);
  assert.equal(sha256(actual), sha256(bytes), `${what} SHA-256`);
  assert.ok(actual.equals(bytes), `${what} bytes`);
}

function freePort() {
  return new Promise((resolvePort, reject) => {
    const server = net.createServer();
    server.unref();
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      const port = typeof address === 'object' && address ? address.port : 0;
      server.close(() => resolvePort(port));
    });
  });
}

function waitForChildExit(child, timeoutMs) {
  if (!child || child.exitCode !== null) return Promise.resolve(true);
  return new Promise((resolveExit) => {
    let done = false;
    const finish = (exited) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      child.off('exit', onExit);
      resolveExit(exited);
    };
    const onExit = () => finish(true);
    const timer = setTimeout(() => finish(false), timeoutMs);
    child.on('exit', onExit);
  });
}

async function waitForNoOwnedProcesses(label) {
  const check = async () => {
    const data = psJson('processes', INSTALL_DIR);
    const all = asArray(data.processes);
    const owned = new Set(LAUNCHED_PIDS);
    const installLower = INSTALL_DIR.toLowerCase();
    for (const p of all) {
      if (p.path && p.path.toLowerCase().startsWith(installLower)) owned.add(p.pid);
    }
    let changed = true;
    while (changed) {
      changed = false;
      for (const p of all) {
        if (!owned.has(p.pid) && owned.has(p.parent)) {
          owned.add(p.pid);
          changed = true;
        }
      }
    }
    const left = all.filter((p) => owned.has(p.pid));
    return left.length === 0 ? [] : left;
  };
  try {
    await waitFor(`no Ligpit or WebView2 process left after ${label}`, 7000, async () => {
      const left = await check();
      if (left.length) return false;
      return true;
    }, 600);
    log(`no leftover processes after ${label}`);
  } catch (error) {
    const left = await check();
    log(`LEFTOVER PROCESSES after ${label}: ${JSON.stringify(left, null, 2)}`);
    writeArtifact(`FAIL-leftover-processes-${safeName(label)}.json`, JSON.stringify(left, null, 2));
    for (const p of left) {
      try {
        spawnSync('taskkill', ['/PID', String(p.pid), '/T', '/F'], { encoding: 'utf8', windowsHide: true });
      } catch {
        // best effort cleanup
      }
    }
    throw error;
  }
}

function holdFile(file) {
  const child = spawn(
    PWSH,
    ['-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', HELPER, 'hold-file', file],
    { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true },
  );
  let stdout = '';
  let stderr = '';
  child.stdout.on('data', (chunk) => {
    stdout += chunk.toString('utf8');
  });
  child.stderr.on('data', (chunk) => {
    stderr += chunk.toString('utf8');
  });
  const release = async () => {
    try {
      child.stdin.write('\n');
      child.stdin.end();
    } catch {
      // already gone
    }
    const exited = await waitForChildExit(child, 3000);
    if (!exited) {
      try {
        child.kill();
      } catch {
        // already gone
      }
      await waitForChildExit(child, 1000);
    }
  };
  return {
    child,
    async waitLocked() {
      try {
        await waitFor(`file handle to hold ${file}`, 8000, () => stdout.includes('LOCKED'), 100);
      } catch (error) {
        throw new Error(`${error.message}; stderr: ${stderr.trim()}`);
      }
      return true;
    },
    release,
  };
}

class AppSession {
  constructor(name) {
    this.name = name;
    this.child = null;
    this.browser = null;
    this.page = null;
    this.port = null;
    this.closed = false;
  }

  async start({ connect = true } = {}) {
    this.port = await freePort();
    const logPath = join(ARTIFACTS, `${safeName(this.name)}-app.log`);
    const fd = openSync(logPath, 'a');
    const args = `--remote-debugging-port=${this.port} --remote-allow-origins=*`;
    this.child = spawn(EXE, [], {
      env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: args },
      stdio: ['ignore', fd, fd],
      windowsHide: false,
    });
    closeSync(fd);
    this.pid = this.child.pid;
    if (this.pid) LAUNCHED_PIDS.add(this.pid);
    log(`[${this.name}] started installed app pid=${this.pid} debugging-port=${this.port}`);
    this.child.on('exit', (code, signal) => {
      log(`[${this.name}] process exited code=${code} signal=${signal}`);
    });
    if (!connect) return null;
    try {
      await waitFor(`WebView2 debugging port ${this.port}`, 20_000, async () => {
        if (this.child.exitCode !== null) throw new Error(`app exited early with code ${this.child.exitCode}`);
        try {
          const response = await fetch(`http://127.0.0.1:${this.port}/json/version`, { signal: AbortSignal.timeout(1000) });
          return response.ok;
        } catch {
          return false;
        }
      }, 300);
      this.browser = await chromium.connectOverCDP(`http://127.0.0.1:${this.port}`, { timeout: 10_000 });
      this.page = await this.attachPage();
      return this.page;
    } catch (error) {
      await this.dumpLaunchFailure();
      throw error;
    }
  }

  async attachPage() {
    const page = await waitFor('a WebView2 page with the Ligpit window', 15_000, async () => {
      for (const context of this.browser.contexts()) {
        for (const candidate of context.pages()) {
          if (candidate.isClosed()) continue;
          try {
            const count = await candidate.locator('.win').count();
            if (count > 0) return candidate;
          } catch {
            // page is still attaching
          }
        }
      }
      return null;
    }, 250);
    page.setDefaultTimeout(10_000);
    await page.locator('.win').waitFor({ state: 'visible', timeout: 15_000 });
    log(`[${this.name}] window ready at ${page.url()}`);
    return page;
  }

  async tryConnectCdp(timeoutMs = 2500) {
    const end = Date.now() + timeoutMs;
    while (Date.now() < end) {
      try {
        const response = await fetch(`http://127.0.0.1:${this.port}/json/version`, { signal: AbortSignal.timeout(700) });
        if (response.ok) {
          this.browser = await chromium.connectOverCDP(`http://127.0.0.1:${this.port}`, { timeout: 5000 });
          this.page = await this.attachPage();
          return true;
        }
      } catch {
        // keep polling until the timeout
      }
      await sleep(250);
    }
    return false;
  }

  async dumpLaunchFailure() {
    try {
      const data = psJson('processes', INSTALL_DIR);
      writeArtifact(`FAIL-${safeName(this.name)}-processes.json`, JSON.stringify(data, null, 2));
      log(`[${this.name}] process snapshot: ${JSON.stringify(asArray(data.processes))}`);
    } catch (error) {
      log(`[${this.name}] could not read processes: ${error.message}`);
    }
    try {
      log(`[${this.name}] app log:\n${readFileSync(join(ARTIFACTS, `${safeName(this.name)}-app.log`), 'utf8')}`);
    } catch {
      // no log file
    }
  }

  async disconnect() {
    const browser = this.browser;
    this.browser = null;
    if (browser) await browser.close().catch(() => {});
  }

  forceKill() {
    if (!this.pid) return;
    log(`[${this.name}] force killing process tree pid=${this.pid}`);
    try {
      spawnSync('taskkill', ['/PID', String(this.pid), '/T', '/F'], { encoding: 'utf8', windowsHide: true });
    } catch {
      // best effort
    }
    this.closed = true;
  }

  async closeWindow(label = 'close window') {
    if (!this.child) return;
    if (this.child.exitCode !== null) {
      await this.disconnect();
      this.closed = true;
      return;
    }
    const info = psJson('close-window', String(this.pid));
    log(`[${this.name}] ${label}: ${JSON.stringify(info)}`);
    const exited = await waitForChildExit(this.child, 9000);
    if (!exited) {
      await this.disconnect();
      this.forceKill();
      await waitForChildExit(this.child, 3000);
      throw new Error(`app pid ${this.pid} did not exit after closing its window`);
    }
    await this.disconnect();
    this.closed = true;
    log(`[${this.name}] exited after ${label} with code ${this.child.exitCode}`);
  }
}

class ScenarioContext {
  constructor(name) {
    this.name = name;
    this.apps = [];
    this.holders = [];
    this.readOnlyPaths = [];
  }

  async launch(name, options) {
    const app = new AppSession(name);
    this.apps.push(app);
    await app.start(options);
    return app;
  }

  async hold(file) {
    const holder = holdFile(file);
    this.holders.push(holder);
    await holder.waitLocked();
    return holder;
  }

  async cleanup() {
    for (const holder of this.holders) {
      try {
        await holder.release();
      } catch (error) {
        log(`[${this.name}] holder release failed: ${error.message}`);
      }
    }
    for (const app of this.apps) {
      if (app.closed || !app.child) continue;
      try {
        await app.closeWindow('cleanup close');
      } catch (error) {
        log(`[${this.name}] cleanup close failed: ${error.message}`);
        app.forceKill();
        await app.disconnect();
      }
    }
    for (const file of this.readOnlyPaths) {
      try {
        ps('set-readonly', file, 'false');
      } catch {
        // file may already be gone
      }
    }
  }
}

async function runScenario(name, fn) {
  if (Date.now() > deadlineAt - 2000) {
    const error = new Error('the total time budget ran out before this scenario started');
    FAILURES.push({ name, error });
    log(`SCENARIO ${name} SKIPPED: ${error.message}`);
    return;
  }
  const ctx = new ScenarioContext(name);
  const remaining = deadlineAt - Date.now();
  log(`=== SCENARIO ${name} START (${Math.round(remaining / 1000)} s budget left) ===`);
  let scenarioFailed = false;
  try {
    await Promise.race([
      fn(ctx),
      new Promise((_, reject) => {
        const timer = setTimeout(() => reject(new Error(`scenario ${name} exceeded ${Math.min(remaining, 120_000)} ms`)), Math.min(remaining, 120_000));
        timer.unref?.();
      }),
    ]);
    log(`=== SCENARIO ${name} PASS ===`);
  } catch (error) {
    scenarioFailed = true;
    FAILURES.push({ name, error });
    log(`=== SCENARIO ${name} FAIL: ${error?.stack ?? error} ===`);
  } finally {
    try {
      await ctx.cleanup();
      await waitForNoOwnedProcesses(name);
    } catch (error) {
      if (!scenarioFailed) FAILURES.push({ name: `${name} cleanup`, error });
      log(`=== SCENARIO ${name} CLEANUP FAIL: ${error?.stack ?? error} ===`);
    }
  }
}

function appDataPaths(known) {
  return {
    appData: join(known.appdata, 'app.ligpit.desktop'),
    localData: join(known.localappdata, 'app.ligpit.desktop'),
  };
}

function freshProfile(known) {
  const { appData, localData } = appDataPaths(known);
  removeQuietly(appData);
  removeQuietly(localData);
  return { appData, localData };
}

function seedVault(known, vaultRoot, files) {
  const { appData } = freshProfile(known);
  mkdirSync(join(vaultRoot, 'Inbox'), { recursive: true });
  const records = files.map(({ name, bytes, extended = false }) => {
    const file = join(vaultRoot, 'Inbox', name);
    if (extended) {
      ps('write-extended', file, bytes.toString('base64'));
    } else {
      writeFileSync(file, bytes);
    }
    return { name, path: file, bytes, hash: sha256(bytes), extended };
  });
  mkdirSync(appData, { recursive: true });
  writeFileSync(
    join(appData, 'settings.json'),
    `${JSON.stringify({ vault_path: vaultRoot, mute: true }, null, 2)}\n`,
    'utf8',
  );
  return records;
}

async function snap(page, name) {
  await capturePage(page, ARTIFACTS, name);
  log(`screenshot ${name}.png and window text ${name}.txt saved`);
}

async function waitDesk(page) {
  await expect(page.locator('.win')).toBeVisible({ timeout: 15_000 });
  await expect(page.getByRole('group', { name: 'Drawers' })).toBeVisible({ timeout: 15_000 });
}

async function selectPaperMatching(page, pattern, label, log) {
  await expect(page.locator('.saved [data-filename]')).toBeVisible({ timeout: 20_000 });
  for (let attempt = 0; attempt < 6; attempt += 1) {
    const sentence = await page.locator('.sentence').innerText().catch(() => '');
    const saved = await page.locator('.saved [data-filename]').count();
    if (saved > 0 && pattern.test(sentence)) return sentence;
    await page.locator('.win').focus();
    await page.keyboard.press(attempt % 2 === 0 ? 'k' : 'j');
    await sleep(500);
  }
  const sentence = await page.locator('.sentence').innerText().catch(() => '');
  throw new Error(`could not select ${label}; current sentence: ${sentence}`);
}

async function stepRunner(pageRef) {
  return makeSteps({ log, artifactDir: ARTIFACTS, page: () => pageRef.current, timeoutMs: STEP_TIMEOUT_MS });
}

async function visitScenario(ctx, known) {
  const documentsDir = join(WORK_ROOT, 'Documents Café');
  mkdirSync(documentsDir, { recursive: true });
  const original = psJson('get-documents');
  writeFileSync(DOCUMENTS_STATE, JSON.stringify(original), 'utf8');
  ps('set-documents', documentsDir);
  documentsChanged = true;
  const resolved = psJson('resolve-documents').resolved;
  log(`Documents known folder set to ${documentsDir}; resolved as ${resolved}`);
  assert.ok(samePath(resolved, documentsDir), `Windows did not redirect the Documents known folder to the temp folder: resolved ${resolved}`);

  freshProfile(known);
  const vaultRoot = join(documentsDir, 'Ligpit Vault');
  const inbox = join(vaultRoot, 'Inbox');
  mkdirSync(inbox, { recursive: true });
  const pdfBytes = twoPageReceiptPdf();
  const pngBytes = readFileSync(RECEIPT_FIXTURE);
  const pdfName = 'a-made-up-receipt.pdf';
  const pngName = 'receipt.png';
  writeFileSync(join(inbox, pdfName), pdfBytes);
  writeFileSync(join(inbox, pngName), pngBytes);
  const pdfSha = sha256(pdfBytes);
  const pngSha = sha256(pngBytes);
  log(`visit vault: ${vaultRoot}`);
  log(`invented papers in Inbox: ${pdfName} (${pdfBytes.length} bytes, sha ${pdfSha.slice(0, 12)}), ${pngName} (${pngBytes.length} bytes, sha ${pngSha.slice(0, 12)})`);

  let app = null;
  const pageRef = { current: null };
  const steps = await stepRunner(pageRef);

  await steps.step('first start on Windows shows the suggested Vault path', async () => {
    app = await ctx.launch('visit-first');
    const page = app.page;
    pageRef.current = page;
    await expect(page.getByRole('heading', { name: 'Where should Ligpit keep your files?' })).toBeVisible({ timeout: 15_000 });
    const shown = (await page.locator('.pathbox').innerText()).trim();
    log(`first-start path shown in window: ${shown} (length ${shown.length})`);
    assert.ok(samePath(shown, vaultRoot), `first start should suggest Documents\\Ligpit Vault (inside the temp Documents folder); got ${shown}`);
    assert.ok(shown.includes(' ') && shown.includes('é'), 'the visit Vault path should contain spaces and an accent');
    const startButton = page.getByRole('button', { name: /^(Continue|Use this folder)$/ });
    await expect(startButton).toBeEnabled({ timeout: 10_000 });
    await snap(page, 'visit-01-first-start');
  });

  await steps.step('choose the folder and see the desk', async () => {
    const page = pageRef.current;
    await page.getByRole('button', { name: /^(Continue|Use this folder)$/ }).click();
    await waitDesk(page);
    for (const folder of ['Inbox', 'Receipts', 'Warranties', 'Bills', 'IDs', 'Medical', 'Important', '.ligpit']) {
      assert.ok(existsSync(join(vaultRoot, folder)), `Vault folder ${folder} should be created on disk`);
    }
    const settingsFile = join(appDataPaths(known).appData, 'settings.json');
    assert.ok(existsSync(settingsFile), 'settings.json should be saved outside the Vault');
    const savedSettings = JSON.parse(readFileSync(settingsFile, 'utf8'));
    assert.ok(samePath(savedSettings.vault_path, vaultRoot), `settings vault_path should be ${vaultRoot}, got ${savedSettings.vault_path}`);
    await expect(page.locator('.sentence')).toBeVisible();
    await snap(page, 'visit-02-desk-after-choosing');
  });

  await steps.step('the real Windows reader reads the picture and the two-page PDF', async () => {
    const page = pageRef.current;
    const picture = await waitFor('Windows OCR record for receipt.png', 45_000, () => {
      const record = readOcrRecord(vaultRoot, pngSha);
      return record && record.state === 'done' ? record : null;
    }).catch((error) => {
      try {
        const ocrDir = join(vaultRoot, '.ligpit', 'ocr');
        log(`OCR folder at timeout: ${JSON.stringify(existsSync(ocrDir) ? readdirSync(ocrDir) : [])}`);
      } catch (readError) {
        log(`could not list OCR folder: ${readError.message}`);
      }
      throw error;
    });
    const pdf = await waitFor('PDF text record for a-made-up-receipt.pdf', 20_000, () => {
      const record = readOcrRecord(vaultRoot, pdfSha);
      return record && record.state === 'done' ? record : null;
    });
    log(`reader for receipt.png: engine=${picture.engine} state=${picture.state} chars=${picture.text.length}`);
    log(`reader for a-made-up-receipt.pdf: engine=${pdf.engine} state=${pdf.state} chars=${pdf.text.length}`);
    writeArtifact('reader-text-picture.txt', picture.raw);
    writeArtifact('reader-text-pdf.txt', pdf.raw);
    assert.match(picture.engine ?? '', /windows/i, 'receipt.png should be read by the Windows.Media.Ocr reader');
    const pictureLower = picture.text.toLowerCase();
    for (const token of ['maple', 'coffee', 'total', '11.75']) {
      assert.ok(pictureLower.includes(token), `Windows OCR text for receipt.png should contain ${token}; got: ${picture.text}`);
    }
    assert.match(pdf.text, /marmalade jar/i, 'PDF text layer should contain the invented item');
    assert.match(pdf.text, /page two of two/i, 'PDF text layer should contain page two');
    const selected = await selectPaperMatching(page, /Marmalade/i, 'the two-page PDF paper', log);
    log(`selected paper sentence: ${selected.replace(/\s+/g, ' ').trim()}`);
    await expect(page.locator('.sentence')).toContainText(/Maple Corner Market/i);
    await expect(page.locator('.sentence')).toContainText(/Marmalade/i);
    const shownFilename = (await page.locator('[data-filename]').innerText()).trim();
    log(`first paper suggested filename: ${shownFilename}`);
    assert.match(shownFilename, /^2026-03-14_Maple-Corner-Market_.*\.pdf$/);
    await snap(page, 'visit-03-read-by-windows');
  }, 50_000);

  await steps.step('file the paper with Enter', async () => {
    const page = pageRef.current;
    await page.keyboard.press('Enter');
    await expect(page.locator('.slip.on')).toContainText('Filed in Receipts.', { timeout: 10_000 });
    const filed = await waitFor('filed PDF on disk under Receipts', 10_000, () => {
      const found = filesWithHash(join(vaultRoot, 'Receipts'), pdfSha);
      return found.length === 1 ? found[0] : null;
    });
    assertFileBytes(filed, pdfBytes, 'filed PDF');
    assert.equal(existsSync(join(inbox, pdfName)), false, 'filed PDF should no longer be in Inbox');
    assertFileBytes(join(inbox, pngName), pngBytes, 'receipt.png still in Inbox');
    assertNoPartials(vaultRoot);
    log(`filed on disk: ${relative(vaultRoot, filed)}`);
    await snap(page, 'visit-04-filed-with-enter');
  });

  await steps.step('Undo puts the paper back with its bytes', async () => {
    const page = pageRef.current;
    await page.locator('.slip.on').getByRole('button', { name: /Undo/ }).click();
    await expect(page.locator('.slip')).toContainText('Put back on your desk.', { timeout: 10_000 });
    await waitFor('PDF restored to Inbox', 10_000, () => existsSync(join(inbox, pdfName)));
    assertFileBytes(join(inbox, pdfName), pdfBytes, 'undone PDF in Inbox');
    assert.equal(filesWithHash(join(vaultRoot, 'Receipts'), pdfSha).length, 0, 'Receipts should have no filed copy after Undo');
    assertNoPartials(vaultRoot);
    await snap(page, 'visit-05-undone');
  });

  await steps.step('file the paper again with Enter', async () => {
    const page = pageRef.current;
    await page.keyboard.press('Enter');
    await expect(page.locator('.slip.on')).toContainText('Filed in Receipts.', { timeout: 10_000 });
    const filed = await waitFor('PDF filed again on disk', 10_000, () => {
      const found = filesWithHash(join(vaultRoot, 'Receipts'), pdfSha);
      return found.length === 1 ? found[0] : null;
    });
    assertFileBytes(filed, pdfBytes, 'refiled PDF');
    assert.equal(existsSync(join(inbox, pdfName)), false, 'refiled PDF should no longer be in Inbox');
    assertNoPartials(vaultRoot);
    log(`filed again on disk: ${relative(vaultRoot, filed)}`);
    await snap(page, 'visit-06-filed-again');
  });

  await steps.step('search for a word from the paper', async () => {
    const page = pageRef.current;
    await page.keyboard.press('Control+K');
    const search = page.getByRole('dialog', { name: 'Search' });
    await expect(search).toBeVisible({ timeout: 5000 });
    const field = search.getByRole('combobox', { name: 'Search names and words' });
    await expect(field).toBeFocused();
    await field.fill('marmalade');
    const results = search.getByRole('listbox', { name: 'Results' }).getByRole('option');
    await expect(results).toHaveCount(1, { timeout: 10_000 });
    await expect(results.first()).toContainText(/marmalade/i);
    await expect(search.getByText('1 file. Arrows to move, Enter to look.')).toBeVisible();
    await snap(page, 'visit-07-search-marmalade');
  });

  await steps.step('open the large view and show the text', async () => {
    const page = pageRef.current;
    await page.keyboard.press('Enter');
    const preview = page.getByRole('dialog', { name: /\.pdf$/ });
    await expect(preview).toBeVisible({ timeout: 10_000 });
    await expect(preview.getByRole('heading', { name: /\.pdf$/ })).toBeVisible();
    await expect(preview.getByText('Page 1 of 2')).toBeVisible();
    await expect(preview.locator('.preview-turn .page')).toHaveAttribute('data-drawn', 'true', { timeout: 10_000 });
    await preview.getByRole('button', { name: 'Show the text' }).click();
    const textPanel = preview.locator('.preview-text');
    await expect(textPanel.locator('pre')).toContainText(/MARMALADE JAR/i);
    await expect(textPanel.locator('pre mark').first()).toBeVisible();
    const text = await textPanel.locator('pre').innerText();
    writeArtifact('reader-text-preview.txt', `${text}\n`);
    await snap(page, 'visit-08-large-view');
  });

  await steps.step('turn to page two in the large view', async () => {
    const page = pageRef.current;
    const preview = page.getByRole('dialog', { name: /\.pdf$/ });
    await preview.getByRole('button', { name: 'Next page' }).click();
    await expect(preview.getByText('Page 2 of 2')).toBeVisible({ timeout: 10_000 });
    await expect(preview.locator('.preview-turn .page')).toHaveAttribute('data-drawn', 'true', { timeout: 10_000 });
    await expect(preview.locator('.preview-text pre')).toContainText(/Page two of two/i);
    await snap(page, 'visit-09-page-two');
  });

  await steps.step('close the large view and the search', async () => {
    const page = pageRef.current;
    await page.getByRole('dialog', { name: /\.pdf$/ }).getByRole('button', { name: /Close/ }).click();
    await expect(page.getByRole('dialog', { name: /\.pdf$/ })).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(page.getByRole('dialog', { name: 'Search' })).toHaveCount(0);
    await expect(page.locator('.win')).toBeFocused();
    assert.equal(filesWithHash(join(vaultRoot, 'Receipts'), pdfSha).length, 1, 'filed PDF should still be in Receipts');
    assertFileBytes(join(inbox, pngName), pngBytes, 'receipt.png still in Inbox');
    assertNoPartials(vaultRoot);
    await snap(page, 'visit-10-preview-closed');
  });

  await steps.step('close the window and leave no process behind', async () => {
    const page = pageRef.current;
    const filedPath = filesWithHash(join(vaultRoot, 'Receipts'), pdfSha)[0];
    assert.ok(filedPath, 'filed PDF path before closing');
    await snap(page, 'visit-11-before-closing-app');
    await app.closeWindow('close window');
    await waitForNoOwnedProcesses('visit app close');
    assertFileBytes(filedPath, pdfBytes, 'filed PDF after closing');
    assertFileBytes(join(inbox, pngName), pngBytes, 'receipt.png after closing');
  });

  await steps.step('start again and everything is where it was', async () => {
    app = await ctx.launch('visit-restart');
    const page = app.page;
    pageRef.current = page;
    await waitDesk(page);
    const filedPath = filesWithHash(join(vaultRoot, 'Receipts'), pdfSha)[0];
    assert.ok(filedPath, 'filed PDF should still be on disk after restart');
    assertFileBytes(filedPath, pdfBytes, 'filed PDF after restart');
    assertFileBytes(join(inbox, pngName), pngBytes, 'receipt.png after restart');
    await expect(page.locator('[data-shelf="Receipts"] em')).toHaveText('1');
    await expect(page.locator('.saved [data-filename]')).toBeVisible({ timeout: 20_000 });
    await expect(page.locator('.sentence')).toContainText(/Maple Corner Market/i);
    await snap(page, 'visit-11-after-restart-desk');
    await page.locator('[data-shelf="Receipts"]').click();
    await expect(page.getByRole('heading', { name: 'Receipts', exact: true })).toBeVisible();
    const rows = page.getByRole('listbox', { name: 'Papers in Receipts' }).getByRole('option');
    await expect(rows).toHaveCount(1);
    await expect(rows.first()).toContainText(/Marmalade/i);
    await expect(page.locator('.filed-path')).toContainText('Receipts/2026/');
    await snap(page, 'visit-12-after-restart-receipts');
    await page.keyboard.press('Escape');
    await expect(page.getByRole('heading', { name: 'Receipts', exact: true })).toHaveCount(0);
    await page.keyboard.press('Control+K');
    const search = page.getByRole('dialog', { name: 'Search' });
    await search.getByRole('combobox', { name: 'Search names and words' }).fill('marmalade');
    await expect(search.getByRole('listbox', { name: 'Results' }).getByRole('option')).toHaveCount(1, { timeout: 10_000 });
    await page.keyboard.press('Escape');
    await expect(search).toHaveCount(0);
    await snap(page, 'visit-13-after-restart-search');
  });

  await steps.step('close the restarted window cleanly', async () => {
    await snap(app.page, 'visit-14-before-closing-restarted');
    await app.closeWindow('close restarted window');
    await waitForNoOwnedProcesses('visit restart close');
    assertNoPartials(vaultRoot);
  });

  ps('restore-documents', DOCUMENTS_STATE);
  documentsChanged = false;
  log(`Documents known folder restored: ${psJson('resolve-documents').resolved}`);
}

async function pathsScenario(ctx, known) {
  const filename = 'made-up-marmalade-jar-receipt-2026.pdf';
  let vaultRoot = join(WORK_ROOT, 'Vault Café With Spaces');
  while (vaultRoot.length < 165) vaultRoot = join(vaultRoot, 'Long Folder Café 1234');
  const wantedRoot = 252 - 7 - filename.length;
  if (vaultRoot.length < wantedRoot) {
    const segment = `More Café Spaces ${'x'.repeat(Math.max(1, wantedRoot - vaultRoot.length - 17))}`;
    vaultRoot = join(vaultRoot, segment);
  }
  const inboxPath = join(vaultRoot, 'Inbox', filename);
  log(`paths vault root length=${vaultRoot.length}: ${vaultRoot}`);
  log(`paths Inbox paper full path length=${inboxPath.length}: ${inboxPath}`);
  assert.ok(vaultRoot.includes(' ') && vaultRoot.includes('é'), 'long Vault path should contain spaces and an accent');
  assert.ok(inboxPath.length >= 248 && inboxPath.length <= 259, `Inbox paper path should be near the 260-character Windows limit, got ${inboxPath.length}`);

  const pdfBytes = singlePageReceiptPdf('Marmalade Jar', '2026-00051');
  const pdfHash = sha256(pdfBytes);
  seedVault(known, vaultRoot, [{ name: filename, bytes: pdfBytes }]);
  mkdirSync(join(vaultRoot, 'Inbox'), { recursive: true });
  // seedVault created the Inbox and wrote the paper; record the path that was used.
  const paperPath = join(vaultRoot, 'Inbox', filename);
  assertFileBytes(paperPath, pdfBytes, 'long-path Inbox paper before start');

  let app = null;
  const pageRef = { current: null };
  const steps = await stepRunner(pageRef);

  await steps.step('the app opens a Vault with spaces, accents and a near-260 Inbox path', async () => {
    app = await ctx.launch('paths-app');
    const page = app.page;
    pageRef.current = page;
    await waitDesk(page);
    const record = await waitFor('long-path PDF text record', 20_000, () => {
      const found = readOcrRecord(vaultRoot, pdfHash);
      return found && found.state === 'done' ? found : null;
    });
    assert.match(record.text, /marmalade jar/i);
    await expect(page.locator('.saved [data-filename]')).toBeVisible({ timeout: 15_000 });
    await expect(page.locator('.sentence')).toContainText(/Maple Corner Market/i);
    await snap(page, 'paths-01-accented-long-vault');
  });

  await steps.step('file and undo from the near-260 path with exact bytes', async () => {
    const page = pageRef.current;
    await page.keyboard.press('Enter');
    await expect(page.locator('.slip.on')).toContainText('Filed in Receipts.', { timeout: 10_000 });
    const filed = await waitFor('PDF filed within the 240 character path budget', 10_000, () => {
      const found = filesWithHash(join(vaultRoot, 'Receipts'), pdfHash);
      return found.length === 1 ? found[0] : null;
    });
    assert.ok(filed.length <= 240, `filed path should stay inside the app's 240-character budget, got ${filed.length}: ${filed}`);
    assertFileBytes(filed, pdfBytes, 'near-260 filed PDF');
    assert.equal(existsSync(paperPath), false, 'paper should leave Inbox when filed');
    log(`near-260 filed path length=${filed.length}: ${relative(vaultRoot, filed)}`);
    assertNoPartials(vaultRoot);
    await snap(page, 'paths-02-filed');
    await page.locator('.slip.on').getByRole('button', { name: /Undo/ }).click();
    await expect(page.locator('.slip')).toContainText(/^Put back/, { timeout: 10_000 });
    const slipText = (await page.locator('.slip').innerText()).trim();
    const restored = await waitFor('near-260 paper restored to Inbox', 10_000, () => {
      const found = filesWithHash(join(vaultRoot, 'Inbox'), pdfHash);
      return found.length === 1 ? found[0] : null;
    });
    assertFileBytes(restored, pdfBytes, 'near-260 undone PDF');
    assert.equal(filesWithHash(join(vaultRoot, 'Receipts'), pdfHash).length, 0);
    log(`near-260 undo result: restored=${relative(vaultRoot, restored)} (length ${restored.length}); slip=${JSON.stringify(slipText)}`);
    assert.equal(restored === paperPath, false, 'near-260 undo is expected to shorten the name to stay inside the path budget');
    assert.match(slipText, /Put back as .*because the old name was taken/i, 'undo should explain a changed restored name');
    assertNoPartials(vaultRoot);
    await snap(page, 'paths-03-undone');
  });

  await steps.step('close the long-path window cleanly', async () => {
    await snap(pageRef.current, 'paths-04-before-closing');
    await app.closeWindow('close long-path window');
    await waitForNoOwnedProcesses('paths close');
  });
}

async function longRootScenario(ctx, known) {
  let vaultRoot = join(WORK_ROOT, 'Long Root');
  while (vaultRoot.length + 1 + 'Folder Name 0123456789'.length <= 243) {
    vaultRoot = join(vaultRoot, 'Folder Name 0123456789');
  }
  if (vaultRoot.length < 244) {
    const need = 244 - vaultRoot.length - 1;
    vaultRoot = join(vaultRoot, `${'é'.repeat(Math.max(1, need - 4))}End`);
  }
  const inbox = join(vaultRoot, 'Inbox');
  const filename = 'made-up-receipt.pdf';
  const paperPath = join(inbox, filename);
  log(`long-root vault root length=${vaultRoot.length}: ${vaultRoot}`);
  log(`long-root Inbox paper full path length=${paperPath.length}`);
  const pdfBytes = singlePageReceiptPdf('Long Root Marmalade Jar', '2026-00052');
  const pdfHash = sha256(pdfBytes);
  const { appData } = freshProfile(known);
  mkdirSync(inbox, { recursive: true });
  ps('write-extended', paperPath, pdfBytes.toString('base64'));
  mkdirSync(appData, { recursive: true });
  writeFileSync(join(appData, 'settings.json'), `${JSON.stringify({ vault_path: vaultRoot, mute: true }, null, 2)}\n`, 'utf8');

  let app = null;
  const pageRef = { current: null };
  const steps = await stepRunner(pageRef);

  await steps.step('a Vault root near 260 characters opens and is read', async () => {
    app = await ctx.launch('long-root-app');
    const page = app.page;
    pageRef.current = page;
    await waitDesk(page);
    const record = await waitFor('long-root PDF text record', 20_000, () => {
      const found = readOcrRecord(vaultRoot, pdfHash);
      return found && found.state === 'done' ? found : null;
    });
    assert.match(record.text, /long root marmalade jar/i);
    await expect(page.locator('.saved [data-filename]')).toBeVisible({ timeout: 15_000 });
    await expect(page.locator('.sentence')).toContainText(/Maple Corner Market/i);
    await snap(page, 'long-root-01-opened');
  });

  await steps.step('filing a paper under a Vault root near 260 either works or refuses safely', async () => {
    const page = pageRef.current;
    await page.keyboard.press('Enter');
    await sleep(2500);
    const slipText = (await page.locator('.slip.on').count()) ? await page.locator('.slip.on').innerText() : '';
    const stillInInbox = psJson('exists-extended', paperPath).exists;
    log(`long-root filing result: stillInInbox=${stillInInbox} slip=${JSON.stringify(slipText)}`);
    if (stillInInbox) {
      const back = Buffer.from(ps('read-extended', paperPath), 'base64');
      assert.ok(back.equals(pdfBytes), 'refused long-root paper must keep its exact bytes in Inbox');
      assert.match(slipText, /couldn.t be moved/i, 'a refused filing should say the paper is still in Inbox');
      assert.equal(psJson('exists-extended', join(vaultRoot, 'Receipts', '2026')).directory, false, 'a refused filing should not leave a year folder');
    } else {
      const listed = psJson('list-extended', join(vaultRoot, 'Receipts'));
      log(`long-root filing wrote under Receipts: ${JSON.stringify(asArray(listed.names))}`);
      const years = asArray(listed.names).filter((name) => /^\d{4}$/.test(name));
      assert.equal(years.length, 1, 'filed long-root paper should have one year folder');
      const files = asArray(psJson('list-extended', join(vaultRoot, 'Receipts', years[0])).names);
      assert.equal(files.length, 1, 'filed long-root paper should have one file');
      const saved = Buffer.from(
        ps('read-extended', join(vaultRoot, 'Receipts', years[0], files[0])),
        'base64',
      );
      assert.ok(saved.equals(pdfBytes), 'filed long-root paper should keep exact bytes');
    }
    assertNoPartials(vaultRoot);
    await snap(page, 'long-root-02-after-enter');
  });

  await steps.step('close the long-root window cleanly', async () => {
    await snap(pageRef.current, 'long-root-03-before-closing');
    await app.closeWindow('close long-root window');
    await waitForNoOwnedProcesses('long-root close');
  });
}

async function troubleScenario(ctx, known) {
  const vaultRoot = join(WORK_ROOT, 'Trouble Vault Café');
  const inbox = join(vaultRoot, 'Inbox');
  const heldBytes = singlePageReceiptPdf('Held Marmalade Jar', '2026-00044');
  const readOnlyBytes = singlePageReceiptPdf('Read Only Marmalade Jar', '2026-00045');
  const heldHash = sha256(heldBytes);
  const readOnlyHash = sha256(readOnlyBytes);
  const heldPath = join(inbox, 'held.pdf');
  const readOnlyPath = join(inbox, 'readonly.pdf');
  const reserved = [
    { name: 'CON.txt', bytes: Buffer.from('made-up reserved CON.txt content\n', 'utf8') },
    { name: 'ends with dot.', bytes: Buffer.from('made-up trailing dot content\n', 'utf8') },
  ];
  seedVault(known, vaultRoot, [
    { name: 'held.pdf', bytes: heldBytes },
    { name: 'readonly.pdf', bytes: readOnlyBytes },
    ...reserved.map((item) => ({ ...item, extended: true })),
  ]);
  for (const item of reserved) item.path = join(inbox, item.name);
  ps('set-readonly', readOnlyPath, 'true');
  ctx.readOnlyPaths.push(readOnlyPath);
  log(`read-only attribute on ${readOnlyPath}: ${JSON.stringify(psJson('get-attributes', readOnlyPath))}`);
  const inboxNames = asArray(psJson('list-extended', inbox).names);
  log(`Inbox names on disk before start (including extended names): ${JSON.stringify(inboxNames)}`);
  for (const item of reserved) {
    assert.ok(inboxNames.includes(item.name), `reserved name ${item.name} should exist on disk`);
  }
  const holder = await ctx.hold(heldPath);

  let app = null;
  const pageRef = { current: null };
  const steps = await stepRunner(pageRef);

  await steps.step('a held-open Inbox paper is read, then filing says it is still in Inbox', async () => {
    app = await ctx.launch('trouble-app');
    const page = app.page;
    pageRef.current = page;
    await waitDesk(page);
    for (const hash of [heldHash, readOnlyHash]) {
      const record = await waitFor(`PDF text record ${hash.slice(0, 8)}`, 20_000, () => {
        const found = readOcrRecord(vaultRoot, hash);
        return found && found.state === 'done' ? found : null;
      });
      assert.match(record.text, /marmalade jar/i);
    }
    const selected = await selectPaperMatching(page, /Held Marmalade Jar/i, 'the held-open PDF', log);
    log(`selected held-open sentence: ${selected.replace(/\s+/g, ' ').trim()}`);
    await expect(page.locator('.sentence')).toContainText(/Held Marmalade Jar/i);
    await snap(page, 'trouble-01-held-open-ready');
    await page.keyboard.press('Enter');
    await expect(page.locator('.slip.on')).toContainText(/couldn.t be moved/i, { timeout: 10_000 });
    assertFileBytes(heldPath, heldBytes, 'held-open PDF stays in Inbox');
    assert.equal(filesWithHash(join(vaultRoot, 'Receipts'), heldHash).length, 0, 'held-open paper should not appear in Receipts');
    assertNoPartials(vaultRoot);
    await snap(page, 'trouble-02-held-open-refused');
  });

  await steps.step('after the other program closes the file, Enter files it with exact bytes', async () => {
    const page = pageRef.current;
    await holder.release();
    await sleep(300);
    await page.keyboard.press('Enter');
    await expect(page.locator('.slip.on')).toContainText('Filed in Receipts.', { timeout: 10_000 });
    const filed = await waitFor('released held-open PDF filed', 10_000, () => {
      const found = filesWithHash(join(vaultRoot, 'Receipts'), heldHash);
      return found.length === 1 ? found[0] : null;
    });
    assertFileBytes(filed, heldBytes, 'filed released PDF');
    assert.equal(existsSync(heldPath), false);
    assertNoPartials(vaultRoot);
    log(`released held-open paper filed at ${relative(vaultRoot, filed)}`);
    await snap(page, 'trouble-03-after-release-filed');
  });

  await steps.step('a read-only Inbox paper is handled without loss', async () => {
    const page = pageRef.current;
    await selectPaperMatching(page, /Read Only Marmalade Jar/i, 'the read-only PDF', log);
    await expect(page.locator('.sentence')).toContainText(/Read Only Marmalade Jar/i);
    await snap(page, 'trouble-04-readonly-ready');
    await page.keyboard.press('Enter');
    await sleep(2500);
    const slipText = (await page.locator('.slip.on').count()) ? await page.locator('.slip.on').innerText() : '';
    const stillThere = existsSync(readOnlyPath);
    log(`read-only filing outcome: stillInInbox=${stillThere} slip=${JSON.stringify(slipText)}`);
    if (stillThere) {
      assertFileBytes(readOnlyPath, readOnlyBytes, 'read-only PDF still in Inbox');
      assert.match(slipText, /couldn.t be moved/i, 'refused read-only filing should say the paper is still in Inbox');
      log('read-only paper was refused safely; clearing the attribute and trying again');
      ps('set-readonly', readOnlyPath, 'false');
      await page.keyboard.press('Enter');
      await expect(page.locator('.slip.on')).toContainText('Filed in Receipts.', { timeout: 10_000 });
    }
    const filed = await waitFor('read-only PDF in Receipts', 10_000, () => {
      const found = filesWithHash(join(vaultRoot, 'Receipts'), readOnlyHash);
      return found.length === 1 ? found[0] : null;
    });
    assertFileBytes(filed, readOnlyBytes, 'read-only PDF bytes after filing');
    assert.equal(existsSync(readOnlyPath), false, 'read-only PDF should leave Inbox');
    ctx.readOnlyPaths.push(filed);
    assertNoPartials(vaultRoot);
    await snap(page, 'trouble-05-readonly-settled');
  });

  await steps.step('names such as CON.txt and one ending in a dot are left untouched and not shown', async () => {
    const page = pageRef.current;
    for (const item of reserved) {
      assert.ok(psJson('exists-extended', item.path).exists, `${item.name} should still exist on disk`);
      const bytes = Buffer.from(ps('read-extended', item.path), 'base64');
      assert.ok(bytes.equals(item.bytes), `${item.name} bytes should be unchanged`);
    }
    const namesAfter = asArray(psJson('list-extended', inbox).names);
    for (const item of reserved) {
      assert.ok(namesAfter.includes(item.name), `${item.name} should still be listed on disk`);
    }
    const windowText = await page.locator('body').innerText();
    assert.ok(!windowText.includes('CON.txt'), 'CON.txt should not be shown as a paper on the desk');
    assert.ok(!windowText.includes('ends with dot.'), 'a trailing-dot name should not be shown as a paper on the desk');
    log(`reserved names remained on disk: ${JSON.stringify(namesAfter)}`);
    await snap(page, 'trouble-06-reserved-names-left-alone');
  });

  await steps.step('close the trouble window cleanly', async () => {
    await snap(pageRef.current, 'trouble-07-before-closing');
    await app.closeWindow('close trouble window');
    await waitForNoOwnedProcesses('trouble close');
  });
}

async function secondStartScenario(ctx, known) {
  const vaultRoot = join(WORK_ROOT, 'Second Start Vault');
  const pdfBytes = singlePageReceiptPdf('Second Start Marmalade Jar', '2026-00046');
  const pdfHash = sha256(pdfBytes);
  const paperPath = join(vaultRoot, 'Inbox', 'second-start.pdf');
  seedVault(known, vaultRoot, [{ name: 'second-start.pdf', bytes: pdfBytes }]);

  let first = null;
  let second = null;
  let third = null;
  const pageRef = { current: null };
  const steps = await stepRunner(pageRef);

  await steps.step('start the first window and confirm the paper is ready', async () => {
    first = await ctx.launch('second-first');
    const page = first.page;
    pageRef.current = page;
    await waitDesk(page);
    const record = await waitFor('first window read record', 20_000, () => {
      const found = readOcrRecord(vaultRoot, pdfHash);
      return found && found.state === 'done' ? found : null;
    });
    assert.match(record.text, /second start marmalade jar/i);
    await expect(page.locator('.saved [data-filename]')).toBeVisible({ timeout: 15_000 });
    await snap(page, 'second-01-first-window');
  });

  await steps.step('start a second copy while the first is open', async () => {
    second = await ctx.launch('second-copy', { connect: false });
    await sleep(4500);
    const info = psJson('process-info', String(second.pid));
    log(`second copy process info after 4.5 s: ${JSON.stringify(info)}`);
    let secondConnected = false;
    if (info.alive) {
      secondConnected = await second.tryConnectCdp(2500);
      log(`second copy CDP connected=${secondConnected}`);
      if (secondConnected) {
        await expect(second.page.locator('.win')).toBeVisible({ timeout: 10_000 });
        log(`second window URL: ${second.page.url()}`);
        await snap(second.page, 'second-02-second-window');
      } else {
        const pages = [];
        for (const context of first.browser.contexts()) {
          for (const page of context.pages()) pages.push({ url: page.url(), closed: page.isClosed() });
        }
        log(`first CDP pages after second start: ${JSON.stringify(pages)}`);
        assert.ok(info.title === 'Ligpit' || info.responding, `second copy should show a responsive Ligpit window or exit; got ${JSON.stringify(info)}`);
      }
    } else {
      log('second copy exited by itself (single-instance behaviour); checking the first window still works');
    }
    await expect(first.page.locator('.sentence')).toContainText(/Second Start Marmalade Jar/i);
    await snap(first.page, 'second-03-first-window-still-usable');
  });

  await steps.step('close the second copy and keep using the first', async () => {
    if (second && !second.closed && second.child && second.child.exitCode === null) {
      await second.closeWindow('close second copy');
    } else {
      log('second copy was already closed');
    }
    await expect(first.page.locator('.sentence')).toContainText(/Second Start Marmalade Jar/i);
    assertFileBytes(paperPath, pdfBytes, 'paper in Inbox after second start');
    await first.page.keyboard.press('Enter');
    await expect(first.page.locator('.slip.on')).toContainText('Filed in Receipts.', { timeout: 10_000 });
    const filed = await waitFor('paper filed after second start', 10_000, () => {
      const found = filesWithHash(join(vaultRoot, 'Receipts'), pdfHash);
      return found.length === 1 ? found[0] : null;
    });
    assertFileBytes(filed, pdfBytes, 'filed after second start');
    assertNoPartials(vaultRoot);
    await snap(first.page, 'second-04-filed-after-second-start');
  });

  await steps.step('close the first window and restart to check the Vault is whole', async () => {
    await snap(first.page, 'second-05-before-closing-first');
    await first.closeWindow('close first window');
    await waitForNoOwnedProcesses('second start first close');
    third = await ctx.launch('second-restart');
    const page = third.page;
    pageRef.current = page;
    await waitDesk(page);
    await expect(page.locator('[data-shelf="Receipts"] em')).toHaveText('1', { timeout: 15_000 });
    await expect(page.locator('.sentence')).toContainText(/Maple Corner Market/i);
    await snap(page, 'second-06-after-restart');
    await snap(page, 'second-07-before-closing-restart');
    await third.closeWindow('close restart window');
    await waitForNoOwnedProcesses('second start restart close');
  });
}

async function closingWhileReadingScenario(ctx, known) {
  const vaultRoot = join(WORK_ROOT, 'Reading Vault Café');
  const files = [];
  for (let index = 1; index <= 8; index += 1) {
    const bytes = readingTestPng(3000, 4000, index * 17);
    files.push({ name: `scan-${index}.png`, bytes });
  }
  const generated = Date.now();
  seedVault(known, vaultRoot, files);
  log(`generated ${files.length} invented 3000x4000 reading pages in ${Date.now() - generated} ms`);
  const inbox = join(vaultRoot, 'Inbox');

  let app = null;
  let restarted = null;
  const pageRef = { current: null };
  const steps = await stepRunner(pageRef);

  await steps.step('catch the Windows reader reading a paper, then close the window', async () => {
    app = await ctx.launch('reading-close');
    const page = app.page;
    pageRef.current = page;
    await waitDesk(page);
    await expect(page.locator('.sheet-wrap.is-reading')).toBeVisible({ timeout: 10_000 });
    const readingText = await page.locator('.reading-now').innerText().catch(() => '');
    log(`window while reading: ${JSON.stringify(readingText)}`);
    await snap(page, 'closing-01-while-reading');
    const closeStarted = Date.now();
    await app.closeWindow('close window while reading');
    log(`window close while reading exited in ${Date.now() - closeStarted} ms`);
    await waitForNoOwnedProcesses('closing while reading');
    for (const item of files) {
      assertFileBytes(join(inbox, item.name), item.bytes, `${item.name} after closing during reading`);
    }
    assertNoPartials(vaultRoot);
  });

  await steps.step('start again and finish reading the paper that was interrupted', async () => {
    restarted = await ctx.launch('reading-restart');
    const page = restarted.page;
    pageRef.current = page;
    await waitDesk(page);
    await waitFor('at least one interrupted paper finishes reading after restart', 40_000, () => {
      const records = files
        .map((item) => readOcrRecord(vaultRoot, sha256(item.bytes)))
        .filter((record) => record && ['done', 'partial', 'no_text', 'failed'].includes(record.state));
      return records.length > 0 ? records[0] : null;
    }, 500);
    await expect(page.locator('.sheet-wrap.is-reading')).toHaveCount(0, { timeout: 40_000 });
    const recordSummary = files.map((item, index) => {
      const record = readOcrRecord(vaultRoot, sha256(item.bytes));
      return { name: item.name, index, state: record?.state ?? 'queued', engine: record?.engine ?? null };
    });
    log(`reading states after restart: ${JSON.stringify(recordSummary)}`);
    await snap(page, 'closing-03-restarted');
    await restarted.closeWindow('close restarted reading window');
    await waitForNoOwnedProcesses('closing while reading restart');
    assertNoPartials(vaultRoot);
  }, 55_000);
}

async function main() {
  log(`Windows installed-app check starting for ${EXE}`);
  log(`artifacts: ${ARTIFACTS}`);
  log(`work folder: ${WORK_ROOT}`);
  log(`total time budget: ${TOTAL_BUDGET_MS / 1000} s, per-step limit: ${STEP_TIMEOUT_MS / 1000} s`);
  assert.ok(existsSync(EXE), `installed executable not found: ${EXE}`);
  const known = psJson('known-paths');
  log(`known folders: ${JSON.stringify(known)}`);
  try {
    await runScenario('visit', (ctx) => visitScenario(ctx, known));
    await runScenario('paths', (ctx) => pathsScenario(ctx, known));
    await runScenario('long-root', (ctx) => longRootScenario(ctx, known));
    await runScenario('trouble', (ctx) => troubleScenario(ctx, known));
    await runScenario('second-start', (ctx) => secondStartScenario(ctx, known));
    await runScenario('closing-while-reading', (ctx) => closingWhileReadingScenario(ctx, known));
  } finally {
    if (documentsChanged) {
      try {
        ps('restore-documents', DOCUMENTS_STATE);
        log('restored the Documents known folder in finally');
      } catch (error) {
        log(`could not restore Documents known folder: ${error.message}`);
        FAILURES.push({ name: 'restore documents', error });
      }
    }
  }
}

let fatal = null;
try {
  await main();
} catch (error) {
  fatal = error;
  log(`FATAL: ${error?.stack ?? error}`);
}

try {
  await waitForNoOwnedProcesses('final');
} catch (error) {
  FAILURES.push({ name: 'final leftovers', error });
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
removeQuietly(WORK_ROOT);
log(`log saved at ${LOG_PATH}`);
process.exit(FAILURES.length ? 1 : 0);
