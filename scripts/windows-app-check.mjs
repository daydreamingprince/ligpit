#!/usr/bin/env node
// Runs the installed Windows app through its real WebView2 window.
//
// The window is reached with a WebView2 debugging port and Playwright's
// connectOverCDP, which is already the pinned browser-test client. A short
// probe tries, in order: WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS, the HKLM (and
// HKCU) WebView2 AdditionalBrowserArguments policy for ligpit.exe, and the app
// started without administrator rights with the environment variable. Elevated
// WebView2 hosts ignore WEBVIEW2_* environment overrides and HKCU policy, and
// honor HKLM policy (Microsoft Learn, "Develop secure WebView2 apps" and
// WebView2 IDL CreateCoreWebView2EnvironmentWithOptions). The shipped app gains
// no port, flag or dependency. tauri-driver was not used: it would add another
// Cargo tool plus an msedgedriver that must match the runner's WebView2 version.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { closeSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, renameSync, rmSync, unlinkSync, writeFileSync } from 'node:fs';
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
import {
  desktopEnv, helperArgv, helperEnv, notRead,
} from './windows-helper-call.mjs';
import {
  HIDDEN_ARG, SHOWN_ARG, UPDATE_BUDGET_MS, UPDATE_INSTALLER_ARGS,
  mainWindow, missingArgs, newLigpitProcess, runasLine,
} from './windows-update-run.mjs';

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const HELPER = join(REPO_ROOT, 'scripts', 'windows-app-helper.ps1');
const DESKTOP_SHOT = join(REPO_ROOT, 'scripts', 'windows-desktop-shot.ps1');
const RECEIPT_FIXTURE = join(REPO_ROOT, 'src-tauri', 'tests', 'fixtures', 'receipt.png');
const PWSH = process.env.LIGPIT_PWSH || 'pwsh';
const WINDOWS_POWERSHELL = process.env.LIGPIT_WINDOWS_POWERSHELL || 'powershell.exe';
const TOTAL_BUDGET_MS = 205_000;
const STEP_TIMEOUT_MS = 35_000;

const startedAt = Date.now();
const deadlineAt = startedAt + TOTAL_BUDGET_MS;

const exeArg = process.argv[2];
const artifactArg = process.argv[3];
if (!exeArg) {
  console.error('usage: node scripts/windows-app-check.mjs <installed-exe> <artifact-dir>');
  process.exit(2);
}
if (!process.env.CI && !process.argv.includes('--wipe-this-pc')) {
  console.error('This check deletes Ligpit settings on this PC and closes Ligpit. Add --wipe-this-pc to run it.');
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
const POLICY_STATE = join(WORK_ROOT, 'webview-policy-original.json');
let documentsChanged = false;
let policyStateSaved = false;
let LAUNCH_PLAN = null;
let ORIGINAL_POLICY = null;
let probeLogLines = [];
let desktopShotError = null;
let windowShotError = null;

function ps(action, ...args) {
  const result = spawnSync(
    PWSH,
    helperArgv(HELPER),
    { encoding: 'utf8', windowsHide: true, timeout: 30_000, env: helperEnv(process.env, action, args) },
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

function probeLog(line) {
  probeLogLines.push(line);
  log(`[probe] ${line}`);
}

function writeProbeArtifact() {
  writeArtifact('probe.txt', `${probeLogLines.join('\n')}\n`);
}

function captureDesktop(pid) {
  const desktopTarget = join(ARTIFACTS, 'desktop-app-open.png');
  const windowTarget = join(ARTIFACTS, 'app-window-open.png');
  const shells = [PWSH, WINDOWS_POWERSHELL].filter((value, index, all) => value && all.indexOf(value) === index);
  const requestEnv = desktopEnv(process.env, {
    desktopPath: desktopTarget,
    windowPath: windowTarget,
    processId: pid || 0,
  });
  const errors = [];
  for (const shell of shells) {
    const result = spawnSync(
      shell,
      helperArgv(DESKTOP_SHOT),
      { encoding: 'utf8', windowsHide: true, timeout: 30_000, env: requestEnv },
    );
    if (result.error) {
      errors.push(`${shell}: ${result.error.message}`);
      continue;
    }
    if (result.status !== 0) {
      errors.push(`${shell} exited ${result.status}: ${(result.stderr || result.stdout || '').trim()}`);
      continue;
    }
    try {
      const lines = (result.stdout || '').trim().split(/\r?\n/).filter(Boolean);
      const info = JSON.parse(lines.at(-1) || '{}');
      if (!info.ok || !existsSync(desktopTarget)) throw new Error(`desktop not written: ${JSON.stringify(info)}`);
      return { ...info, desktopTarget, windowTarget };
    } catch (error) {
      errors.push(`${shell}: ${error.message}`);
    }
  }
  throw new Error(`desktop screenshot failed with ${shells.join(' and ')}: ${errors.join('; ')}`);
}

function parseOcrRaw(raw) {
  const split = raw.indexOf('\n\n');
  if (split < 0) return null;
  const fields = {};
  for (const line of raw.slice(0, split).split(/\r?\n/)) {
    const at = line.indexOf(':');
    if (at > 0) fields[line.slice(0, at).trim()] = line.slice(at + 1).trim();
  }
  if (!fields.state) return null;
  return {
    engine: fields.engine && fields.engine !== 'none' ? fields.engine : null,
    state: fields.state,
    rotation: fields.rotation ? Number(fields.rotation) : null,
    text: raw.slice(split + 2),
    raw,
  };
}

// Long Vault roots push .ligpit/ocr/<sha>.txt past 260 characters. Node can
// usually read those too, but fall back to the helper's extended path read.
function readOcrRecordWindows(vault, hash) {
  const file = join(vault, '.ligpit', 'ocr', `${hash}.txt`);
  let raw = null;
  try {
    raw = readFileSync(file, 'utf8');
  } catch {
    try {
      raw = Buffer.from(ps('read-extended', file), 'base64').toString('utf8');
    } catch {
      return null;
    }
  }
  return parseOcrRaw(raw);
}

function webviewArgs(port) {
  return `--remote-debugging-port=${port} --remote-debugging-address=127.0.0.1 --remote-allow-origins=*`;
}

function baseEnv() {
  const env = { ...process.env };
  delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS;
  return env;
}

function envWithWebViewArgs(port) {
  return { ...baseEnv(), WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: webviewArgs(port) };
}

function processSnapshot() {
  return asArray(psJson('processes', INSTALL_DIR).processes);
}

function appFamily(snapshot, rootPid) {
  const owned = new Set([rootPid]);
  let changed = true;
  while (changed) {
    changed = false;
    for (const item of snapshot) {
      if (!owned.has(item.pid) && owned.has(item.parent)) {
        owned.add(item.pid);
        changed = true;
      }
    }
  }
  return snapshot.filter((item) => owned.has(item.pid));
}

function msEdgeArgumentCheck(snapshot, rootPid, port) {
  const family = appFamily(snapshot, rootPid);
  const edges = family.filter((item) => (item.name || '').toLowerCase() === 'msedgewebview2.exe');
  const needle = `--remote-debugging-port=${port}`;
  const matching = edges.filter((item) => (item.command || '').includes(needle));
  return {
    argPresent: matching.length > 0,
    matchingCommands: matching.map((item) => item.command),
    edgeCommands: edges.map((item) => item.command),
  };
}

function pdfHelperProcesses(snapshot = processSnapshot()) {
  return snapshot.filter((item) => (item.command || '').includes('--ligpit-pdf-helper'));
}

function isMainLigpitProcess(item) {
  if ((item.name || '').toLowerCase() !== 'ligpit.exe') return false;
  const command = (item.command || '').toLowerCase();
  if (command.includes('--ligpit-pdf-helper') || command.includes('--ligpit-ocr-helper')) return false;
  if (item.path && item.path.toLowerCase() === EXE.toLowerCase()) return true;
  return command.includes(EXE.toLowerCase());
}

async function portListeners(port) {
  return asArray(psJson('port-listeners', String(port)).listeners);
}

async function ensurePortFree(port) {
  const listeners = await portListeners(port);
  if (listeners.length > 0) throw new Error(`port ${port} on 127.0.0.1 is already in use: ${JSON.stringify(listeners)}`);
}

async function waitPidGone(pid, timeoutMs) {
  try {
    await waitFor(`process ${pid} to exit`, timeoutMs, () => {
      const info = psJson('process-info', String(pid));
      return !info.alive;
    }, 250);
    return true;
  } catch {
    return false;
  }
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

function recycleBinMatches(root, hash) {
  const driveRoot = path.parse(path.resolve(root)).root;
  return walkFiles(join(driveRoot, '$Recycle.Bin')).filter(
    (file) => path.basename(file).startsWith('$R') && shaOrNull(file) === hash,
  );
}

function recycleMetadataPartner(recycledFile) {
  const name = path.basename(recycledFile);
  assert.ok(name.startsWith('$R'), `not a recycled $R file: ${recycledFile}`);
  return join(path.dirname(recycledFile), `$I${name.slice(2)}`);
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
      const name = (p.name || '').toLowerCase();
      const command = (p.command || '').toLowerCase();
      if (name === 'ligpit.exe') owned.add(p.pid);
      if (name === 'msedgewebview2.exe' && (command.includes('--webview-exe-name=ligpit.exe') || command.includes('app.ligpit.desktop'))) owned.add(p.pid);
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
    await waitFor(`no Ligpit, PDF helper, or WebView2 process left after ${label}`, 7000, async () => {
      const left = await check();
      if (left.length) return false;
      return true;
    }, 600);
    log(`no leftover Ligpit, PDF helper, or WebView2 processes after ${label}`);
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
    helperArgv(HELPER),
    { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true, env: helperEnv(process.env, 'hold-file', [file]) },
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

async function launchLimitedProcess(port, label) {
  const before = new Set(processSnapshot().filter(isMainLigpitProcess).map((item) => item.pid));
  const launcher = spawn('runas.exe', ['/trustlevel:0x20000', EXE], {
    env: envWithWebViewArgs(port),
    stdio: ['ignore', 'pipe', 'pipe'],
    windowsHide: true,
  });
  let stdout = '';
  let stderr = '';
  launcher.stdout.on('data', (chunk) => { stdout += chunk.toString('utf8'); });
  launcher.stderr.on('data', (chunk) => { stderr += chunk.toString('utf8'); });
  let pid = null;
  try {
    pid = await waitFor(`limited-rights app process for ${label}`, 8000, () => {
      const found = processSnapshot()
        .filter(isMainLigpitProcess)
        .find((item) => !before.has(item.pid) && !LAUNCHED_PIDS.has(item.pid));
      return found ? found.pid : null;
    }, 300);
  } catch (error) {
    try {
      if (launcher.exitCode === null) spawnSync('taskkill', ['/PID', String(launcher.pid), '/T', '/F'], { encoding: 'utf8', windowsHide: true });
    } catch {
      // best effort
    }
    throw new Error(`${error.message}; runas exit=${launcher.exitCode} stdout=${JSON.stringify(stdout.trim())} stderr=${JSON.stringify(stderr.trim())}`);
  }
  LAUNCHED_PIDS.add(pid);
  log(`[${label}] started limited-rights app pid=${pid} debugging-port=${port} via runas /trustlevel:0x20000`);
  return { pid, launcher, stdout: () => stdout.trim(), stderr: () => stderr.trim() };
}

async function launchProbeRegular(mode, port) {
  const logPath = join(ARTIFACTS, `probe-${mode}-app.log`);
  const fd = openSync(logPath, 'a');
  const env = mode === 'registry' ? baseEnv() : envWithWebViewArgs(port);
  const child = spawn(EXE, [], {
    env,
    stdio: ['ignore', fd, fd],
    windowsHide: false,
  });
  closeSync(fd);
  if (child.pid) LAUNCHED_PIDS.add(child.pid);
  probeLog(`way ${mode}: started pid=${child.pid} port=${port} envSet=${mode === 'env' ? webviewArgs(port) : '(deleted)'}`);
  return { pid: child.pid, child, launcher: null, mode, port };
}

async function closeLaunchedApp(launch, label) {
  if (!launch) return;
  if (launch.pid) {
    try {
      const info = psJson('close-window', String(launch.pid));
      probeLog(`${label}: close window pid=${launch.pid} -> ${JSON.stringify(info)}`);
    } catch (error) {
      probeLog(`${label}: close window call failed: ${error.message}`);
    }
    if (launch.child) {
      const exited = await waitForChildExit(launch.child, 9000);
      if (!exited) {
        spawnSync('taskkill', ['/PID', String(launch.pid), '/T', '/F'], { encoding: 'utf8', windowsHide: true });
        await waitForChildExit(launch.child, 2000);
      }
    } else {
      const exited = await waitPidGone(launch.pid, 7000);
      if (!exited) {
        spawnSync('taskkill', ['/PID', String(launch.pid), '/T', '/F'], { encoding: 'utf8', windowsHide: true });
        await waitPidGone(launch.pid, 2000);
      }
    }
  }
  if (launch.launcher && launch.launcher.exitCode === null) {
    probeLog(`${label}: runas launcher still running pid=${launch.launcher.pid}; ending it`);
    spawnSync('taskkill', ['/PID', String(launch.launcher.pid), '/T', '/F'], { encoding: 'utf8', windowsHide: true });
  }
  try {
    await waitForNoOwnedProcesses(label);
  } catch (error) {
    probeLog(`${label}: leftover process failure: ${error.message}`);
    throw error;
  }
}

async function probePortAndArguments(port, pid, timeoutMs = 4000) {
  const started = Date.now();
  let opened = false;
  let openedMs = null;
  let version = null;
  while (Date.now() - started < timeoutMs) {
    try {
      const response = await fetch(`http://127.0.0.1:${port}/json/version`, {
        signal: AbortSignal.timeout(450),
      });
      if (response.ok) {
        const data = await response.json().catch(() => ({}));
        opened = true;
        openedMs = Date.now() - started;
        version = data.Browser ?? data['User-Agent'] ?? null;
        break;
      }
    } catch {
      // keep polling until four seconds have passed
    }
    await sleep(120);
  }
  const snapshot = processSnapshot();
  const argument = msEdgeArgumentCheck(snapshot, pid, port);
  let listeners = [];
  if (opened) {
    try {
      listeners = await portListeners(port);
    } catch (error) {
      probeLog(`could not read listeners for port ${port}: ${error.message}`);
    }
  }
  return {
    opened,
    openedMs,
    waitTimeoutMs: timeoutMs,
    version,
    argPresent: argument.argPresent,
    matchingCommands: argument.matchingCommands,
    listeners,
  };
}

async function restoreWebPolicy(label) {
  if (!policyStateSaved) return;
  try {
    const restored = psJson('webview-policy-restore', POLICY_STATE);
    log(`[probe] WebView2 policy restore (${label}): ${JSON.stringify(restored)}`);
    const after = psJson('webview-policy-get');
    log(`[probe] WebView2 policy after restore: ${JSON.stringify(after)}`);
    for (const hive of ['HKLM', 'HKCU']) {
      const before = ORIGINAL_POLICY?.[hive];
      const now = after[hive];
      if (before?.valueExisted) {
        if (!now?.valueExisted || now.value !== before.value) {
          throw new Error(`${hive} ligpit.exe WebView2 policy did not match its original value after restore: before=${JSON.stringify(before)} after=${JSON.stringify(now)}`);
        }
      } else if (now?.valueExisted) {
        throw new Error(`the test ligpit.exe WebView2 policy is still set in ${hive}: ${JSON.stringify(after)}`);
      }
    }
  } catch (error) {
    log(`[probe] WebView2 policy restore failed: ${error.message}`);
    FAILURES.push({ name: 'restore WebView2 policy', error });
  }
}

async function runProbe() {
  const probeStarted = Date.now();
  probeLogLines = [];
  try {
    const elevation = psJson('elevation');
    probeLog(`process elevation: ${JSON.stringify(elevation)}`);
  } catch (error) {
    probeLog(`could not read process elevation: ${error.message}`);
  }
  try {
    const webview = psJson('webview2-version');
    probeLog(`WebView2 installed versions: ${JSON.stringify(asArray(webview.versions))}; running paths: ${JSON.stringify(asArray(webview.runningPaths))}`);
  } catch (error) {
    probeLog(`could not read WebView2 versions: ${error.message}`);
  }
  probeLog(`exe: ${EXE}; node user: ${process.env.USERNAME || ''}`);
  let policySetupError = null;
  try {
    const original = psJson('webview-policy-get');
    ORIGINAL_POLICY = original;
    writeFileSync(POLICY_STATE, JSON.stringify(original), 'utf8');
    policyStateSaved = true;
    writeArtifact('webview-policy-original.json', `${JSON.stringify(original, null, 2)}\n`);
    probeLog(`WebView2 policy before probe: ${JSON.stringify(original)}`);
    if (original.HKLM?.valueExisted || original.HKCU?.valueExisted) {
      probeLog('an existing ligpit.exe WebView2 policy was found; it will be restored after the check');
    }
    try {
      const cleared = psJson('webview-policy-clear');
      probeLog(`clear WebView2 policy before probe: ${JSON.stringify(cleared)}`);
    } catch (error) {
      policySetupError = `could not clear WebView2 policy before probe: ${error.message}`;
      probeLog(policySetupError);
    }
  } catch (error) {
    policySetupError = `could not read and save WebView2 policy before probe: ${error.message}`;
    probeLog(policySetupError);
  }
  const ways = [];

  const closeProbeLaunch = async (launch, label) => {
    if (!launch) return;
    try {
      await closeLaunchedApp(launch, label);
    } catch (error) {
      probeLog(`${label} cleanup failed: ${error.message}`);
      FAILURES.push({ name: `${label} cleanup`, error });
    }
  };

  const recordWay = (index, name, port, check, failure) => {
    const loopbackOnly = check.listeners.length > 0 && check.listeners.every((item) => item.address === '127.0.0.1');
    const worked = !failure && check.opened && check.argPresent && loopbackOnly;
    let errorText = failure || null;
    if (!worked && !errorText) {
      if (!check.opened) {
        errorText = `debugging port ${port} did not open within ${check.waitTimeoutMs ?? 4000} ms`;
      } else if (!check.argPresent) {
        errorText = `--remote-debugging-port=${port} was missing from the msedgewebview2.exe command line`;
      } else if (!loopbackOnly) {
        errorText = `debugging port listeners were not only 127.0.0.1: ${JSON.stringify(check.listeners)}`;
      } else {
        errorText = 'debugging way did not meet the checks';
      }
    }
    if (!worked) probeLog(`way ${index} (${name}) FAILED: ${errorText}`);
    probeLog(`way ${index} result: worked=${worked}${errorText ? ` error=${errorText}` : ''}; elapsed=${Date.now() - probeStarted} ms`);
    ways.push({
      way: name,
      worked,
      port,
      error: errorText,
      portOpened: check.opened,
      argumentInCommandLine: check.argPresent,
      listeners: check.listeners,
    });
    return worked;
  };

  // Way 1: documented environment variable.
  {
    let port = null;
    let launch = null;
    let check = { opened: false, openedMs: null, version: null, argPresent: false, listeners: [] };
    let failure = null;
    try {
      port = await freePort();
      launch = await launchProbeRegular('env', port);
      check = await probePortAndArguments(port, launch.pid);
      probeLog(`way 1 (environment variable): port=${port} openedWithin4s=${check.opened} openedMs=${check.openedMs} argumentInMsEdgeCommandLine=${check.argPresent} listeners=${JSON.stringify(check.listeners)}`);
      if (check.version) probeLog(`way 1 WebView2 browser version: ${check.version}`);
      if (!check.argPresent) probeLog('way 1 msedgewebview2.exe command line had no --remote-debugging-port');
      try {
        const windowInfo = psJson('process-info', String(launch.pid));
        probeLog(`way 1 app window while open: ${JSON.stringify(windowInfo)}`);
      } catch (error) {
        probeLog(`could not read the app window while open: ${error.message}`);
      }
      try {
        await sleep(600);
        const info = captureDesktop(launch.pid);
        if (Array.isArray(info.windows) && info.windows.length > 0) {
          probeLog(`Ligpit top-level windows at picture time: ${JSON.stringify(info.windows)}`);
        }
        const foreground = info.foreground || {};
        const foregroundText = `${foreground.title || '(no title)'} (pid ${foreground.pid ?? '?'}, process ${foreground.process || '?'}, class ${foreground.className || '?'})`;
        probeLog(`window in front before desktop picture: ${foregroundText}; Ligpit window brought to front=${Boolean(info.broughtToFront)}; pinned above other windows=${Boolean(info.pinnedForPicture)}; target=${JSON.stringify(info.target)}`);
        if (!info.broughtToFront) {
          probeLog(`could not bring the Ligpit window to the front (${info.bringError || 'foreground stayed on another window'}); carrying on`);
        }
        if (info.desktop?.ok) probeLog(`desktop picture saved with app open: ${JSON.stringify(info.desktop)}`);
        if (info.window?.ok) {
          probeLog(`Ligpit window picture saved: ${JSON.stringify(info.window)}`);
        } else {
          windowShotError = info.window?.error || 'window picture was not saved';
          probeLog(`Ligpit window picture failed: ${windowShotError}`);
        }
      } catch (error) {
        desktopShotError = error.message;
        if (!windowShotError) windowShotError = error.message;
        probeLog(`pictures with app open failed: ${error.message}`);
      }
    } catch (error) {
      failure = error.message;
      probeLog(`way 1 (environment variable) failed with: ${error.message}`);
    } finally {
      await closeProbeLaunch(launch, 'probe-way-1');
    }
    if (recordWay(1, 'environment variable', port, check, failure)) {
      LAUNCH_PLAN = { mode: 'env' };
      probeLog('CHOSEN WAY: environment variable (WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS)');
      writeProbeArtifact();
      return;
    }
  }

  // Way 2: machine (and current-user) WebView2 policy registry value.
  {
    let port = null;
    let launch = null;
    let check = { opened: false, openedMs: null, version: null, argPresent: false, listeners: [] };
    let failure = null;
    let worked = false;
    try {
      if (policySetupError) throw new Error(`WebView2 policy was not prepared: ${policySetupError}`);
      port = await freePort();
      await ensurePortFree(port);
      probeLog(`way 2 (registry policy): free 127.0.0.1 port ${port} checked; arguments=${webviewArgs(port)}`);
      const setResult = psJson('webview-policy-set', webviewArgs(port));
      probeLog(`way 2 registry policy set: ${JSON.stringify(setResult)}`);
      const anySet = Boolean(setResult.HKLM?.ok || setResult.HKCU?.ok);
      if (!anySet) throw new Error(`could not write HKLM or HKCU WebView2 policy: ${JSON.stringify(setResult)}`);
      launch = await launchProbeRegular('registry', port);
      check = await probePortAndArguments(port, launch.pid);
      probeLog(`way 2 (registry policy): port=${port} openedWithin4s=${check.opened} openedMs=${check.openedMs} argumentInMsEdgeCommandLine=${check.argPresent} listeners=${JSON.stringify(check.listeners)}`);
      if (check.version) probeLog(`way 2 WebView2 browser version: ${check.version}`);
      if (!check.argPresent) probeLog('way 2 msedgewebview2.exe command line had no --remote-debugging-port');
      const loopbackOnly = check.listeners.length > 0 && check.listeners.every((item) => item.address === '127.0.0.1');
      worked = check.opened && check.argPresent && loopbackOnly;
    } catch (error) {
      failure = error.message;
      worked = false;
      probeLog(`way 2 (registry policy) failed with: ${error.message}`);
    } finally {
      await closeProbeLaunch(launch, 'probe-way-2');
      if (!worked) await restoreWebPolicy('after failed way 2');
    }
    if (recordWay(2, 'registry policy', port, check, failure)) {
      LAUNCH_PLAN = { mode: 'registry', fixedPort: port };
      probeLog(`CHOSEN WAY: registry policy HKLM/HKCU AdditionalBrowserArguments for ligpit.exe with fixed 127.0.0.1 port ${port}`);
      writeProbeArtifact();
      return;
    }
  }

  // Way 3: start without administrator rights, then the environment variable works.
  {
    let port = null;
    let launch = null;
    let check = { opened: false, openedMs: null, version: null, argPresent: false, listeners: [] };
    let failure = null;
    try {
      port = await freePort();
      launch = await launchLimitedProcess(port, 'probe-way-3');
      probeLog(`way 3 (limited rights + environment variable): started pid=${launch.pid} port=${port} runas stdout=${JSON.stringify(launch.stdout())} stderr=${JSON.stringify(launch.stderr())}`);
      check = await probePortAndArguments(port, launch.pid, 4000);
      probeLog(`way 3 (limited rights + environment variable): port=${port} openedWithin4s=${check.opened} openedMs=${check.openedMs} argumentInMsEdgeCommandLine=${check.argPresent} listeners=${JSON.stringify(check.listeners)}`);
      if (check.version) probeLog(`way 3 WebView2 browser version: ${check.version}`);
      if (!check.argPresent) probeLog('way 3 msedgewebview2.exe command line had no --remote-debugging-port');
    } catch (error) {
      failure = error.message;
      probeLog(`way 3 (limited rights + environment variable) failed with: ${error.message}`);
    } finally {
      if (launch) await closeProbeLaunch({ pid: launch.pid, child: null, launcher: launch.launcher }, 'probe-way-3');
    }
    if (recordWay(3, 'limited rights environment', port, check, failure)) {
      LAUNCH_PLAN = { mode: 'limited-env' };
      probeLog('CHOSEN WAY: app started with limited rights via runas /trustlevel:0x20000 and WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS');
      writeProbeArtifact();
      return;
    }
  }

  const elapsed = Date.now() - probeStarted;
  probeLog(`NO DEBUGGING WAY WORKED after ${elapsed} ms; ways=${JSON.stringify(ways)}`);
  writeProbeArtifact();
  throw new Error(`None of the three WebView2 debugging ways worked in ${elapsed} ms: ${JSON.stringify(ways)}`);
}

class AppSession {
  constructor(name) {
    this.name = name;
    this.child = null;
    this.launcher = null;
    this.browser = null;
    this.page = null;
    this.port = null;
    this.mode = null;
    this.closed = false;
  }

  async start({ connect = true, allowBusyPort = false } = {}) {
    const mode = LAUNCH_PLAN?.mode ?? 'env';
    let port;
    if (mode === 'registry') {
      if (!LAUNCH_PLAN?.fixedPort) throw new Error('registry launch selected without a fixed port');
      port = LAUNCH_PLAN.fixedPort;
      if (!allowBusyPort) await ensurePortFree(port);
    } else {
      port = await freePort();
    }
    this.mode = mode;
    this.port = port;
    const logPath = join(ARTIFACTS, `${safeName(this.name)}-app.log`);
    if (mode === 'limited-env') {
      const launch = await launchLimitedProcess(port, this.name);
      this.pid = launch.pid;
      this.child = null;
      this.launcher = launch.launcher;
      log(`[${this.name}] runas stdout=${JSON.stringify(launch.stdout())} stderr=${JSON.stringify(launch.stderr())}`);
    } else {
      const fd = openSync(logPath, 'a');
      const env = mode === 'registry' ? baseEnv() : envWithWebViewArgs(port);
      this.child = spawn(EXE, [], {
        env,
        stdio: ['ignore', fd, fd],
        windowsHide: false,
      });
      closeSync(fd);
      this.pid = this.child.pid;
      if (this.pid) LAUNCHED_PIDS.add(this.pid);
      log(`[${this.name}] started installed app pid=${this.pid} debugging-port=${port} mode=${mode}`);
      this.child.on('exit', (code, signal) => {
        log(`[${this.name}] process exited code=${code} signal=${signal}`);
      });
    }
    if (!connect) return null;
    try {
      await waitFor(`WebView2 debugging port ${this.port}`, 15_000, async () => {
        if (this.child && this.child.exitCode !== null) throw new Error(`app exited early with code ${this.child.exitCode}`);
        try {
          const response = await fetch(`http://127.0.0.1:${this.port}/json/version`, { signal: AbortSignal.timeout(1000) });
          return response.ok;
        } catch {
          return false;
        }
      }, 300);
      // The port can answer before a busy runner lets the debugger in, so a slow first try gets a second one.
      const connect = () => chromium.connectOverCDP(`http://127.0.0.1:${this.port}`, { timeout: 10_000 });
      this.browser = await connect().catch((error) => {
        if (!/Timeout/.test(String(error))) throw error;
        log(`debugger did not answer in time, trying once more: ${String(error).split('\n')[0]}`);
        return connect();
      });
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
    if (this.mode === 'limited-env') {
      log(`[${this.name}] limited-rights launch pid=${this.pid}; if it never appeared, check the runas log lines above`);
    }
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
    if (this.pid) {
      log(`[${this.name}] force killing process tree pid=${this.pid}`);
      try {
        spawnSync('taskkill', ['/PID', String(this.pid), '/T', '/F'], { encoding: 'utf8', windowsHide: true });
      } catch {
        // best effort
      }
    }
    if (this.launcher && this.launcher.exitCode === null) {
      try {
        spawnSync('taskkill', ['/PID', String(this.launcher.pid), '/T', '/F'], { encoding: 'utf8', windowsHide: true });
      } catch {
        // best effort
      }
    }
    this.closed = true;
  }

  async closeWindow(label = 'close window') {
    if (!this.pid) return;
    if (this.child && this.child.exitCode !== null) {
      await this.disconnect();
      this.closed = true;
      return;
    }
    if (!this.child) {
      const info = psJson('process-info', String(this.pid));
      if (!info.alive) {
        await this.disconnect();
        this.closed = true;
        return;
      }
    }
    const info = psJson('close-window', String(this.pid));
    log(`[${this.name}] ${label}: ${JSON.stringify(info)}`);
    let exited;
    if (this.child) {
      exited = await waitForChildExit(this.child, 9000);
    } else {
      exited = await waitPidGone(this.pid, 7000);
    }
    if (!exited) {
      await this.disconnect();
      this.forceKill();
      if (this.child) await waitForChildExit(this.child, 3000);
      else await waitPidGone(this.pid, 2000);
      throw new Error(`app pid ${this.pid} did not exit after closing its window`);
    }
    if (this.launcher && this.launcher.exitCode === null) {
      log(`[${this.name}] ending leftover runas launcher pid=${this.launcher.pid}`);
      try {
        spawnSync('taskkill', ['/PID', String(this.launcher.pid), '/T', '/F'], { encoding: 'utf8', windowsHide: true });
      } catch {
        // best effort
      }
    }
    await this.disconnect();
    this.closed = true;
    log(`[${this.name}] exited after ${label}${this.child ? ` with code ${this.child.exitCode}` : ' (limited-rights pid gone)'}`);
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
      if (app.closed || !app.pid) continue;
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
    const ligpitAttrs = psJson('get-attributes', join(vaultRoot, '.ligpit'));
    assert.ok(ligpitAttrs.directory, '.ligpit should still be a directory');
    assert.ok(ligpitAttrs.hidden, `.ligpit should be hidden on Windows; got ${JSON.stringify(ligpitAttrs)}`);
    for (const visible of [vaultRoot, inbox, join(vaultRoot, 'Receipts'), join(vaultRoot, '.ligpit', 'metadata')]) {
      const attrs = psJson('get-attributes', visible);
      assert.equal(attrs.hidden, false, `${visible} should not be hidden`);
    }
    assert.ok(Array.isArray(savedSettings.hidden_ligpit_folders) && savedSettings.hidden_ligpit_folders.some((path) => samePath(path, vaultRoot)), `settings should remember the handled .ligpit folder, got ${JSON.stringify(savedSettings.hidden_ligpit_folders)}`);
    log('verified only the .ligpit folder is hidden and the handled folder is recorded in settings');
    mkdirSync(join(vaultRoot, '.ligpit', 'imported'), { recursive: true });
    writeFileSync(join(vaultRoot, '.ligpit', 'imported', pngSha), '1\n');
    log('seeded the copied-in mark for receipt.png so Remove says Copy moved');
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

  await steps.step('remove a waiting paper to the Recycle Bin and Undo puts it back', async () => {
    const page = pageRef.current;
    let binnedPath = null;
    let partnerPath = null;
    try {
      const selected = await selectPaperMatching(page, /Coffee|11\.75/i, 'the waiting receipt.png', log);
      log(`selected waiting picture sentence: ${selected.replace(/\s+/g, ' ').trim()}`);
      await page.locator('.stage [data-remove]').click();
      const dialog = page.getByRole('alertdialog');
      await expect(dialog).toBeVisible({ timeout: 10_000 });
      await expect(dialog.getByRole('button', { name: 'Move to Recycle Bin' })).toBeVisible();
      await dialog.getByRole('button', { name: 'Move to Recycle Bin' }).click();
      await expect(page.locator('.slip.on')).toContainText('Copy moved to the Recycle Bin.', { timeout: 10_000 });
      await waitFor('receipt.png left Inbox for the Recycle Bin', 10_000, () => !existsSync(join(inbox, pngName)));
      binnedPath = await waitFor('receipt.png in the Recycle Bin by hash', 10_000, () => {
        const matches = recycleBinMatches(vaultRoot, pngSha);
        return matches.length > 0 ? matches[0] : null;
      });
      partnerPath = recycleMetadataPartner(binnedPath);
      assertFileBytes(binnedPath, pngBytes, 'recycled receipt.png');
      assert.ok(existsSync(partnerPath), `$I partner should exist in the Recycle Bin: ${partnerPath}`);
      log(`Recycle Bin has receipt.png as ${binnedPath} (sha ${pngSha.slice(0, 12)}), $I partner ${partnerPath}`);
      await page.locator('.slip.on').getByRole('button', { name: /Undo/ }).click();
      await expect(page.locator('.slip')).toContainText('Put back.', { timeout: 10_000 });
      await waitFor('receipt.png back in Inbox', 10_000, () => existsSync(join(inbox, pngName)));
      assertFileBytes(join(inbox, pngName), pngBytes, 'receipt.png after Undo from the Recycle Bin');
      assert.equal(existsSync(binnedPath), false, 'the recycled $R file should be gone after Undo');
      assert.equal(existsSync(partnerPath), false, 'its own $I partner should be gone after Undo');
      await snap(page, 'visit-06b-recycled-and-undone');
    } catch (error) {
      if (binnedPath && existsSync(binnedPath) && !existsSync(join(inbox, pngName))) {
        try { renameSync(binnedPath, join(inbox, pngName)); } catch {}
      }
      if (partnerPath && existsSync(partnerPath)) {
        try { unlinkSync(partnerPath); } catch {}
      }
      throw error;
    }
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
    await expect(search.getByText('1 paper. Arrows to move, Enter to look.')).toBeVisible();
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
      const found = readOcrRecordWindows(vaultRoot, pdfHash);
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
      const found = readOcrRecordWindows(vaultRoot, pdfHash);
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
  mkdirSync(join(vaultRoot, '.ligpit'), { recursive: true });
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
    const migratedAttrs = psJson('get-attributes', join(vaultRoot, '.ligpit'));
    assert.ok(migratedAttrs.directory, 'the existing .ligpit folder should remain a directory');
    assert.ok(migratedAttrs.hidden, `an existing 0.1.0 .ligpit folder should be hidden when opened; got ${JSON.stringify(migratedAttrs)}`);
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
    await expect(page.locator('.slip.on')).toContainText('This file is open in another app', { timeout: 10_000 });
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
    const launchStarted = Date.now();
    second = await ctx.launch('second-copy', { connect: false, allowBusyPort: true });
    let secondExited = false;
    if (second.child) {
      secondExited = await waitForChildExit(second.child, 4500);
    } else if (second.pid) {
      secondExited = await waitPidGone(second.pid, 4500);
    }
    const secondInfo = second.pid ? psJson('process-info', String(second.pid)) : { alive: false };
    secondExited = secondExited || !secondInfo.alive;
    const behaviour = secondExited ? 'single-instance (the second process exited)' : 'another Ligpit window opened';
    log(`second start behaviour: ${behaviour} after ${Date.now() - launchStarted} ms; second process=${JSON.stringify(secondInfo)}`);
    assert.ok(secondExited, `a second start should bring the first window forward instead of opening a second Ligpit process; saw ${JSON.stringify(secondInfo)}`);
    // Its reading helpers run from the same file, so they are not counted as another Ligpit.
    const ligpitPids = processSnapshot()
      .filter(isMainLigpitProcess)
      .map((item) => item.pid);
    log(`Ligpit processes after second start: ${JSON.stringify(ligpitPids)}`);
    assert.deepEqual(ligpitPids, [first.pid], `only the first Ligpit process should remain after a second start; saw ${JSON.stringify(ligpitPids)}`);
    const firstInfo = psJson('process-info', String(first.pid));
    log(`first window after second start: ${JSON.stringify(firstInfo)}`);
    assert.ok(firstInfo.alive, 'the first Ligpit process should stay open after a second start');
    await expect(first.page.locator('.sentence')).toContainText(/Second Start Marmalade Jar/i);
    await sleep(800);
    let foreground = psJson('foreground-window');
    if (foreground.pid !== first.pid) {
      await sleep(500);
      foreground = psJson('foreground-window');
    }
    const foregroundText = `${foreground.title || '(no title)'} (pid ${foreground.pid}, process ${foreground.process || '?'})`;
    log(`window in front after second start: ${foregroundText}; first pid=${first.pid}`);
    assert.equal(foreground.pid, first.pid, `a second start should bring the first Ligpit window to the front; foreground was ${foregroundText}`);
    if (second.launcher && second.launcher.exitCode === null) {
      log(`second copy runas launcher still running pid=${second.launcher.pid}; ending it`);
      spawnSync('taskkill', ['/PID', String(second.launcher.pid), '/T', '/F'], { encoding: 'utf8', windowsHide: true });
      await waitForChildExit(second.launcher, 2000);
    }
    second.closed = true;
    await snap(first.page, 'second-03-first-window-still-usable');
  });

  await steps.step('close the second copy and keep using the first', async () => {
    if (second && !second.closed && second.pid) {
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
    const receiptsDrawer = page.locator('[data-shelf="Receipts"]');
    await expect(page.locator('[data-shelf="Receipts"] em')).toHaveText('1', { timeout: 15_000 });
    await expect(receiptsDrawer).toContainText(/Second Start Marmalade Jar/i);
    await expect(page.locator('.sentence')).toHaveCount(0);
    log('after restart the desk is empty; the Receipts drawer counts 1 and names the filed paper');
    await snap(page, 'second-06-after-restart');
    await page.keyboard.press('Control+K');
    const search = page.getByRole('dialog', { name: 'Search' });
    await expect(search).toBeVisible({ timeout: 5000 });
    const field = search.getByRole('combobox', { name: 'Search names and words' });
    await expect(field).toBeFocused();
    await field.fill('marmalade');
    const results = search.getByRole('listbox', { name: 'Results' }).getByRole('option');
    await expect(results).toHaveCount(1, { timeout: 10_000 });
    await expect(results.first()).toContainText(/Second Start Marmalade Jar/i);
    await snap(page, 'second-07-search-after-restart');
    await page.keyboard.press('Escape');
    await expect(search).toHaveCount(0);
    const filed = await waitFor('filed paper on disk after restart', 10_000, () => {
      const found = filesWithHash(join(vaultRoot, 'Receipts'), pdfHash);
      return found.length === 1 ? found[0] : null;
    });
    assertFileBytes(filed, pdfBytes, 'filed paper after restart');
    log(`filed paper after restart: ${relative(vaultRoot, filed)} (${pdfBytes.length} bytes)`);
    assertNoPartials(vaultRoot);
    await snap(page, 'second-08-before-closing-restart');
    await third.closeWindow('close restart window');
    await waitForNoOwnedProcesses('second start restart close');
  });
}

async function closingWhileReadingScenario(ctx, known) {
  const vaultRoot = join(WORK_ROOT, 'Reading Vault Café');
  const files = [];
  const pdfBytes = twoPageReceiptPdf();
  files.push({ name: 'aa-reading-paper.pdf', bytes: pdfBytes });
  for (let index = 1; index <= 12; index += 1) {
    const bytes = readingTestPng(3000, 4000, index * 17);
    files.push({ name: `scan-${index}.png`, bytes });
  }
  const generated = Date.now();
  seedVault(known, vaultRoot, files);
  log(`generated ${files.length} invented reading papers (one two-page PDF and twelve 3000x4000 pages) in ${Date.now() - generated} ms`);
  const inbox = join(vaultRoot, 'Inbox');

  let app = null;
  let restarted = null;
  const pageRef = { current: null };
  const steps = await stepRunner(pageRef);

  await steps.step('keep a PDF helper alive, wait for reading to be under way, then close the window', async () => {
    app = await ctx.launch('reading-close');
    const page = app.page;
    pageRef.current = page;
    await waitDesk(page);
    await selectPaperMatching(page, /Marmalade/i, 'the PDF paper', log);
    const helpers = await waitFor('the PDF helper process while the PDF paper is on the desk', 15_000, () => {
      const found = pdfHelperProcesses();
      return found.length ? found : null;
    }, 400);
    log(`PDF helper process alive before close: ${JSON.stringify(helpers.map((item) => ({ pid: item.pid, parent: item.parent, command: item.command })))}`);
    const reading = await waitFor('the reading count to be under way before closing', 20_000, async () => {
      const meter = page.getByRole('progressbar', { name: 'Reading your files' });
      if (await meter.count() === 0) return null;
      const done = Number(await meter.getAttribute('aria-valuenow'));
      const total = Number(await meter.getAttribute('aria-valuemax'));
      if (total !== files.length || done <= 0 || done >= total) return null;
      const line = (await page.locator('.batch').innerText()).replace(/\s+/g, ' ').trim();
      return { done, total, line };
    }, 200);
    assert.match(reading.line, new RegExp(`^Reading\\s+\\d+\\s+of\\s+${files.length}$`), 'the desk should show the reading count while reading is under way');
    const unfinishedBeforeClose = files.filter((item) => {
      const record = readOcrRecord(vaultRoot, sha256(item.bytes));
      return !record || !['done', 'partial', 'no_text', 'failed'].includes(record.state);
    });
    assert.ok(unfinishedBeforeClose.length > 0, 'at least one paper should still be unfinished when the window closes');
    const helpersNow = pdfHelperProcesses();
    assert.ok(helpersNow.length > 0, 'the PDF helper process should still be alive before closing while reading');
    log(`window while reading: ${JSON.stringify(reading.line)} (${reading.done} of ${reading.total}); unfinished=${unfinishedBeforeClose.length}; PDF helpers=${helpersNow.length}`);
    await snap(page, 'closing-01-while-reading');
    const closeStarted = Date.now();
    await app.closeWindow('close window while reading');
    log(`window close while reading exited in ${Date.now() - closeStarted} ms`);
    await waitForNoOwnedProcesses('closing while reading');
    const helpersAfter = pdfHelperProcesses();
    assert.equal(helpersAfter.length, 0, `PDF helper processes left after close: ${JSON.stringify(helpersAfter.map((item) => item.command))}`);
    for (const item of files) {
      assertFileBytes(join(inbox, item.name), item.bytes, `${item.name} after closing during reading`);
    }
    assertNoPartials(vaultRoot);
  });

  await steps.step('start again and finish reading the papers that were interrupted', async () => {
    restarted = await ctx.launch('reading-restart');
    const page = restarted.page;
    pageRef.current = page;
    await waitDesk(page);
    const expectedNames = files.map((item) => item.name).sort();
    const actualNames = readdirSync(inbox).sort();
    assert.deepEqual(actualNames, expectedNames, `all ${files.length} papers should be in Inbox after restart`);
    for (const item of files) {
      assertFileBytes(join(inbox, item.name), item.bytes, `${item.name} after restart`);
    }
    log(`all ${files.length} papers are in Inbox with the same bytes after restart`);
    await waitFor('all interrupted papers finish reading after restart', 40_000, () => {
      const records = files.map((item) => readOcrRecord(vaultRoot, sha256(item.bytes)));
      return records.every((record) => record && ['done', 'partial', 'no_text', 'failed'].includes(record.state));
    }, 500);
    for (const item of files) {
      assertFileBytes(join(inbox, item.name), item.bytes, `${item.name} after reading finished`);
    }
    const helperAfterRestart = pdfHelperProcesses();
    log(`PDF helpers after restart with the PDF on the desk: ${JSON.stringify(helperAfterRestart.map((item) => ({ pid: item.pid, command: item.command })))}`);
    const recordSummary = files.map((item, index) => {
      const record = readOcrRecord(vaultRoot, sha256(item.bytes));
      return { name: item.name, index, state: record?.state ?? 'queued', engine: record?.engine ?? null };
    });
    log(`reading states after restart: ${JSON.stringify(recordSummary)}`);
    assert.deepEqual(notRead(recordSummary), [], 'every interrupted paper should be read after the restart');
    await snap(page, 'closing-02-restarted');
    await restarted.closeWindow('close restarted reading window');
    await waitForNoOwnedProcesses('closing while reading restart');
    for (const item of files) {
      assertFileBytes(join(inbox, item.name), item.bytes, `${item.name} after closing the restarted window`);
    }
    assert.equal(pdfHelperProcesses().length, 0, 'no PDF helper should remain after closing the restarted window');
    assertNoPartials(vaultRoot);
  }, 55_000);
}

// The updater starts our installer with the old app's arguments after /ARGS and
// adds --ligpit-shown. This runs the built installer the same way and looks at
// what Windows then shows: the arguments of the new process and its window.
const NSIS_DIR = join(REPO_ROOT, 'src-tauri', 'target', 'release', 'bundle', 'nsis');

function windowsOf(pid) {
  return asArray(psJson('windows-of', String(pid)).windows);
}

function endProcessTree(pid) {
  const result = spawnSync('taskkill', ['/PID', String(pid), '/T', '/F'], { encoding: 'utf8', windowsHide: true });
  log(`[update] taskkill pid=${pid} exit=${result.status} ${(result.stdout || result.stderr || '').trim()}`);
}

async function runUpdateRestartCheck() {
  const started = Date.now();
  const left = () => {
    const ms = UPDATE_BUDGET_MS - (Date.now() - started);
    if (ms <= 0) throw new Error(`the update restart check ran past its ${UPDATE_BUDGET_MS / 1000} s`);
    return ms;
  };
  const say = (text) => log(`[update +${((Date.now() - started) / 1000).toFixed(1)} s] ${text}`);
  const seen = { processes: [], windows: [] };
  let installerPid = null;
  let appPid = null;
  try {
    const setups = existsSync(NSIS_DIR) ? readdirSync(NSIS_DIR).filter((name) => name.endsWith('-setup.exe')) : [];
    assert.equal(setups.length, 1, `expected one built *-setup.exe in ${NSIS_DIR}, found ${JSON.stringify(setups)}`);
    // The updater runs the download from a temporary folder, not from the build folder.
    const setup = join(WORK_ROOT, 'Ligpit-update-installer.exe');
    writeFileSync(setup, readFileSync(join(NSIS_DIR, setups[0])));
    say(`installer ${setups[0]} copied to ${setup}; switches: ${UPDATE_INSTALLER_ARGS.join(' ')}`);
    await waitForNoOwnedProcesses('before the update restart check');

    const before = new Set(processSnapshot().map((item) => item.pid));
    const ways = [
      ['as the updater does', () => spawn(setup, UPDATE_INSTALLER_ARGS, { stdio: 'ignore' })],
      // The installer restarts the app as the desktop user. A runner that is an
      // administrator with no desktop shell to borrow that from needs this.
      ['without administrator rights (runas)', () => spawn('runas.exe', ['/trustlevel:0x20000', runasLine(setup, UPDATE_INSTALLER_ARGS)], { stdio: 'ignore', windowsHide: true })],
    ];
    let found = null;
    for (const [way, start] of ways) {
      const installer = start();
      installerPid = installer.pid ?? null;
      let startError = null;
      installer.on('error', (error) => { startError = error; });
      say(`started the installer ${way}, pid=${installerPid}`);
      const exited = await waitForChildExit(installer, Math.min(left(), 35_000));
      say(`${way}: ${exited ? `the started program exited with code ${installer.exitCode}` : 'the installer is still running'}${startError ? `; ${startError.message}` : ''}`);
      try {
        // runas returns at once, so this wait also covers its installation.
        found = await waitFor('a new Ligpit process', Math.min(left(), 30_000), () => {
          seen.processes = processSnapshot();
          return newLigpitProcess(seen.processes, before);
        }, 500);
      } catch (error) {
        say(`${way}: ${error.message}`);
        if (!exited && installerPid) endProcessTree(installerPid);
        continue;
      }
      break;
    }
    assert.ok(found, 'the installer did not start a new Ligpit after the update (/R /ARGS)');
    appPid = found.pid;
    LAUNCHED_PIDS.add(appPid);
    say(`new Ligpit pid=${appPid} path=${found.path} command=${found.command}`);
    assert.ok(samePath(found.path || '', EXE), `the updated app should be the installed ${EXE}, got ${found.path}`);
    const missing = missingArgs(found.command, [HIDDEN_ARG, SHOWN_ARG]);
    assert.deepEqual(missing, [], `the installer did not hand on ${missing.join(' and ')}; the new Ligpit was started as: ${found.command}`);
    const visibleStarted = Date.now();
    await waitFor('the window of the restarted Ligpit to be visible', Math.min(left(), 20_000), () => {
      seen.windows = windowsOf(appPid);
      return mainWindow(seen.windows)?.visible === true;
    }, 500);
    const visibleMs = Date.now() - visibleStarted;
    say(`PASS both arguments arrived and the window is visible after ${visibleMs} ms: ${JSON.stringify(seen.windows)}`);
    endProcessTree(appPid);
    await waitForNoOwnedProcesses('update restart');

    const child = spawn(EXE, [HIDDEN_ARG], { stdio: 'ignore' });
    appPid = child.pid;
    LAUNCHED_PIDS.add(appPid);
    say(`started the installed app with only ${HIDDEN_ARG}, pid=${appPid}`);
    await waitFor('the hidden Ligpit to create its window and page', Math.min(left(), 15_000), () => {
      seen.windows = windowsOf(appPid);
      seen.processes = processSnapshot();
      return mainWindow(seen.windows) !== null
        && appFamily(seen.processes, appPid).some((item) => (item.name || '').toLowerCase() === 'msedgewebview2.exe');
    }, 500);
    // The window is shown when the page has loaded, so watch for longer than
    // the visible start above took.
    const watchMs = Math.min(left(), Math.max(8000, visibleMs * 2));
    say(`window exists; watching it for ${watchMs} ms`);
    const watchUntil = Date.now() + watchMs;
    do {
      seen.windows = windowsOf(appPid);
      assert.ok(child.exitCode === null, `the hidden Ligpit exited with code ${child.exitCode}`);
      assert.equal(mainWindow(seen.windows)?.visible, false, `a start with only ${HIDDEN_ARG} must keep its window hidden; windows: ${JSON.stringify(seen.windows)}`);
      await sleep(1000);
    } while (Date.now() < watchUntil);
    say(`PASS the window stayed hidden: ${JSON.stringify(seen.windows)}`);
  } catch (error) {
    say(`FAIL ${error?.stack ?? error}`);
    const ours = seen.processes.filter((item) => /ligpit|installer|setup/i.test(`${item.name} ${item.command}`));
    say(`processes last seen: ${JSON.stringify(ours)}`);
    say(`windows last seen: ${JSON.stringify(seen.windows)}`);
    writeArtifact('FAIL-update-restart.json', JSON.stringify(seen, null, 2));
    FAILURES.push({ name: 'update restart', error });
  } finally {
    if (appPid) endProcessTree(appPid);
    if (installerPid) spawnSync('taskkill', ['/PID', String(installerPid), '/T', '/F'], { windowsHide: true });
  }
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
    await runProbe();
    log(`probe finished; using launch plan ${JSON.stringify(LAUNCH_PLAN)} in ${((Date.now() - startedAt) / 1000).toFixed(1)} s from start`);
    await runScenario('visit', (ctx) => visitScenario(ctx, known));
    await runScenario('paths', (ctx) => pathsScenario(ctx, known));
    await runScenario('long-root', (ctx) => longRootScenario(ctx, known));
    await runScenario('trouble', (ctx) => troubleScenario(ctx, known));
    await runScenario('second-start', (ctx) => secondStartScenario(ctx, known));
    await runScenario('closing-while-reading', (ctx) => closingWhileReadingScenario(ctx, known));
  } finally {
    await restoreWebPolicy('main finally');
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

// After main, so the WebView2 policy and the Documents folder are back as they were.
await runUpdateRestartCheck();

try {
  await waitForNoOwnedProcesses('final');
} catch (error) {
  FAILURES.push({ name: 'final leftovers', error });
}

if (!existsSync(join(ARTIFACTS, 'desktop-app-open.png'))) {
  FAILURES.push({ name: 'desktop screenshot', error: new Error(desktopShotError || 'desktop-app-open.png was not saved') });
}
if (!existsSync(join(ARTIFACTS, 'app-window-open.png'))) {
  FAILURES.push({ name: 'app window screenshot', error: new Error(windowShotError || 'app-window-open.png was not saved') });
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
