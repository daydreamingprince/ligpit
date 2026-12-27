// Node-side proof that helper values reach the PowerShell script through the
// environment, never as command-line arguments PowerShell could bind.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import {
  DESKTOP_REQUEST_ENV,
  HELPER_REQUEST_ENV,
  desktopEnv,
  desktopRequest,
  helperArgv,
  helperEnv,
  helperRequest,
  notRead,
} from './windows-helper-call.mjs';
import {
  HIDDEN_ARG, SHOWN_ARG, UPDATE_BUDGET_MS, UPDATE_INSTALLER_ARGS,
  mainWindow, missingArgs, newLigpitProcess, runasLine,
} from './windows-update-run.mjs';

const ROOT = join(import.meta.dirname, '..');

test('helper arguments stay out of argv and keep every dangerous character in JSON', () => {
  const flags = '--remote-debugging-port=51028 --remote-debugging-address=127.0.0.1 --remote-allow-origins=*';
  const argv = helperArgv('/repo/scripts/windows-app-helper.ps1');
  assert.deepEqual(argv, [
    '-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass',
    '-File', '/repo/scripts/windows-app-helper.ps1',
  ]);
  assert.equal(argv.some((part) => part.includes('remote-debugging-port')), false);
  const json = helperRequest('webview-policy-set', [flags]);
  assert.deepEqual(JSON.parse(json), { action: 'webview-policy-set', arg1: flags });
  assert.equal(json.includes('--remote-debugging-port=51028'), true);
});

test('helper request keeps quotes, backslashes, accents, empty strings and dash prefixes', () => {
  const values = [
    'D:\\a\\_temp\\Documents Café\\Inbox\\-leading.pdf',
    '',
    '-just-a-dash-value',
    'ends with dot.',
  ];
  const json = helperRequest('write-extended', values);
  assert.deepEqual(JSON.parse(json), {
    action: 'write-extended',
    arg1: values[0],
    arg2: '',
    arg3: '-just-a-dash-value',
    arg4: 'ends with dot.',
  });
  assert.equal(json.length < 10_000, true);
});

test('helperRequest refuses an oversized environment payload with a clear error', () => {
  assert.throws(
    () => helperRequest('write-extended', ['x'.repeat(40_000)]),
    /safe environment limit/,
  );
});

test('helperEnv merges the JSON request without changing the caller env object', () => {
  const base = { PATH: '/bin', HOME: '/tmp/home' };
  const env = helperEnv(base, 'webview-policy-set', ['--remote-debugging-port=1234']);
  assert.equal(base[HELPER_REQUEST_ENV], undefined);
  assert.equal(env.PATH, '/bin');
  assert.deepEqual(JSON.parse(env[HELPER_REQUEST_ENV]), {
    action: 'webview-policy-set',
    arg1: '--remote-debugging-port=1234',
  });
});

test('desktop request carries both picture paths and the pid through the environment', () => {
  const request = desktopRequest({
    desktopPath: '/artifacts/desktop-app-open.png',
    windowPath: '/artifacts/app-window-open.png',
    processId: 7912,
  });
  assert.deepEqual(JSON.parse(request), {
    desktopPath: '/artifacts/desktop-app-open.png',
    windowPath: '/artifacts/app-window-open.png',
    processId: 7912,
  });
  const env = desktopEnv({ PATH: '/bin' }, {
    desktopPath: '/artifacts/desktop-app-open.png',
    windowPath: '/artifacts/app-window-open.png',
    processId: '7912',
  });
  assert.equal(JSON.parse(env[DESKTOP_REQUEST_ENV]).processId, 7912);
  assert.equal(env.PATH, '/bin');
});

test(
  'a fake helper receives the exact JSON value from Node with no value arguments',
  { skip: process.platform === 'win32' },
  () => {
  const dir = mkdtempSync(join(os.tmpdir(), 'ligpit-helper-call-'));
  try {
    const fake = join(dir, 'fake-pwsh');
    writeFileSync(fake, '#!/bin/sh\nprintf \'%s\' "$LIGPIT_HELPER_REQUEST"\n', 'utf8');
    chmodSync(fake, 0o755);
    const flags = '--remote-debugging-port=51028 --remote-debugging-address=127.0.0.1 --remote-allow-origins=*';
    const argv = helperArgv(join(dir, 'windows-app-helper.ps1'));
    const result = spawnSync(fake, argv, {
      encoding: 'utf8',
      env: helperEnv(process.env, 'webview-policy-set', [flags]),
    });
    assert.equal(result.error, undefined);
    assert.equal(result.status, 0);
    assert.deepEqual(JSON.parse(result.stdout), { action: 'webview-policy-set', arg1: flags });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  },
);

test('the PowerShell scripts read their request from the environment and not from a param block', () => {
  const helper = readFileSync(join(ROOT, 'scripts', 'windows-app-helper.ps1'), 'utf8');
  const desktop = readFileSync(join(ROOT, 'scripts', 'windows-desktop-shot.ps1'), 'utf8');
  const check = readFileSync(join(ROOT, 'scripts', 'windows-app-check.mjs'), 'utf8');
  assert.equal(/^\s*param\s*\(/im.test(helper), false, 'helper must not bind command-line parameters');
  assert.equal(/^\s*param\s*\(/im.test(desktop), false, 'desktop shot must not bind command-line parameters');
  assert.match(helper, /\$env:LIGPIT_HELPER_REQUEST/);
  assert.match(desktop, /\$env:LIGPIT_DESKTOP_REQUEST/);
  assert.match(check, /helperEnv\(process\.env,\s*action,\s*args\)/);
  assert.match(check, /helperEnv\(process\.env,\s*'hold-file'/);
  assert.match(check, /desktopEnv\(process\.env/);
  assert.equal(check.includes('HELPER, action'), false, 'no helper action or value may be passed on argv');
  assert.match(helper, /taskkill\.exe \/PID/, 'close-window keeps a graceful taskkill fallback');
  assert.match(desktop, /GetTopLevelWindows/, 'desktop shot picks the app window from its own top-level windows');
});

test('round 4 checks require single-instance second start, reading count progress, and a visible desktop window', () => {
  const helper = readFileSync(join(ROOT, 'scripts', 'windows-app-helper.ps1'), 'utf8');
  const desktop = readFileSync(join(ROOT, 'scripts', 'windows-desktop-shot.ps1'), 'utf8');
  const check = readFileSync(join(ROOT, 'scripts', 'windows-app-check.mjs'), 'utf8');
  assert.match(helper, /'foreground-window'/, 'helper can report which window is in front');
  assert.match(desktop, /SetWindowPos/, 'desktop shot pins the app window above other top-level windows while capturing');
  assert.match(desktop, /SetTopmost\(\$handle, \$false\)/, 'desktop shot clears the temporary topmost flag');
  assert.match(check, /foreground-window/, 'second-start check observes the first window in front');
  assert.match(check, /Reading your files/, 'closing-while-reading waits for the reading count');
  assert.match(check, /second start behaviour:/, 'second-start check states which behaviour it saw');
});

test('a paper that failed to read does not count as read', () => {
  const records = [{ state: 'done' }, { state: 'no_text' }, { state: 'failed' }, null];
  assert.deepEqual(notRead(records), [{ state: 'failed' }, null]);
});

test('the Windows check refuses to wipe a PC that is not a CI runner', () => {
  const result = spawnSync(
    process.execPath,
    [join(ROOT, 'scripts', 'windows-app-check.mjs'), 'no-such.exe'],
    { encoding: 'utf8', env: { ...process.env, CI: '' } },
  );
  assert.equal(result.status, 2);
  assert.match(result.stderr, /--wipe-this-pc/);
});

test('the update run gives the installer the switches the updater gives it, in its order', () => {
  const config = JSON.parse(readFileSync(join(ROOT, 'src-tauri', 'tauri.conf.json'), 'utf8'));
  assert.equal(config.plugins.updater.windows.installMode, 'passive', 'the switches below are for a passive update');
  const rust = readFileSync(join(ROOT, 'src-tauri', 'src', 'login_start.rs'), 'utf8');
  assert.ok(rust.includes(`HIDDEN_START_ARG: &str = "${HIDDEN_ARG}"`));
  assert.ok(rust.includes(`SHOWN_START_ARG: &str = "${SHOWN_ARG}"`));
  // tauri-plugin-updater 2.14.1, updater_parameters: install mode, /UPDATE,
  // restart, /ARGS, the old arguments, then the app's installer arguments.
  assert.deepEqual(UPDATE_INSTALLER_ARGS, ['/P', '/UPDATE', '/R', '/ARGS', '--ligpit-hidden', '--ligpit-shown']);
});

test('the update run picks the new app process, not an old one or a helper', () => {
  const rows = [
    { pid: 4, name: 'Ligpit.exe', command: 'C:\\x\\ligpit.exe' },
    { pid: 5, name: 'ligpit.exe', command: 'C:\\x\\ligpit.exe --ligpit-pdf-helper' },
    { pid: 6, name: 'msedgewebview2.exe', command: '--webview-exe-name=ligpit.exe' },
    { pid: 7, name: 'ligpit.exe', command: '"C:\\x\\ligpit.exe" --ligpit-hidden --ligpit-shown' },
  ];
  assert.equal(newLigpitProcess(rows, new Set([4])).pid, 7);
  assert.equal(newLigpitProcess(rows, new Set([4, 7])), null);
});

test('the update run wants each start argument as a whole word', () => {
  assert.deepEqual(missingArgs('"C:\\a b\\ligpit.exe" --ligpit-hidden --ligpit-shown', [HIDDEN_ARG, SHOWN_ARG]), []);
  assert.deepEqual(missingArgs('ligpit.exe --ligpit-hidden', [HIDDEN_ARG, SHOWN_ARG]), [SHOWN_ARG]);
  assert.deepEqual(missingArgs('ligpit.exe --ligpit-shown-not', [SHOWN_ARG]), [SHOWN_ARG]);
  assert.deepEqual(missingArgs(undefined, [SHOWN_ARG]), [SHOWN_ARG]);
});

test('only a visible window called Ligpit counts as the main window', () => {
  const windows = [
    { title: '', className: 'tray', visible: true },
    { title: 'Ligpit', className: 'Tauri Window', visible: false },
  ];
  assert.equal(mainWindow(windows).visible, false);
  assert.equal(mainWindow([windows[0]]), null);
  assert.equal(mainWindow([...windows, { title: 'Ligpit', className: 'Tauri Window', visible: true }]).visible, true);
});

test('the runas line for the installer is one program with its switches', () => {
  assert.equal(
    runasLine('D:\\t\\setup.exe', ['/P', '/R']),
    'D:\\t\\setup.exe /P /R',
  );
  assert.throws(() => runasLine('D:\\my folder\\setup.exe', []), /space/);
});

test('the update run has its own limit under two minutes and the CI step allows for it', () => {
  assert.ok(UPDATE_BUDGET_MS <= 120_000);
  const workflow = readFileSync(join(ROOT, '.github', 'workflows', 'ci.yml'), 'utf8');
  const step = workflow.slice(workflow.indexOf('- name: Drive the installed Windows app'));
  assert.match(step, /^[^\n]*\n\s+timeout-minutes: 6\n/);
  const check = readFileSync(join(ROOT, 'scripts', 'windows-app-check.mjs'), 'utf8');
  assert.match(check, /await runUpdateRestartCheck\(\)/);
});
