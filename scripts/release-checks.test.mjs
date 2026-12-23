import test from 'node:test';
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

import { REQUIRED_CHECKS, failedChecks } from './release-checks.mjs';

const script = fileURLToPath(new URL('./release-checks.mjs', import.meta.url));
const run = (name, id, conclusion = 'success', status = 'completed') => ({
  name,
  id,
  status,
  conclusion: status === 'completed' ? conclusion : null,
  app: { slug: 'github-actions' },
});
const passing = () => REQUIRED_CHECKS.map((name, index) => run(name, index + 1));
const without = (name) => passing().filter((item) => item.name !== name);

test('passes when every needed check succeeded', () => {
  assert.deepEqual(failedChecks(passing()), []);
});

test('stops on a failed, running or missing check', () => {
  assert.deepEqual(failedChecks([...without('macos'), run('macos', 50, 'failure')]), ['macos: failure']);
  assert.deepEqual(failedChecks([...without('notices'), run('notices', 50, null, 'in_progress')]), [
    'notices: not finished',
  ]);
  assert.deepEqual(failedChecks(without('cargo-deny-advisories')), ['cargo-deny-advisories: missing']);
  assert.equal(failedChecks([]).length, REQUIRED_CHECKS.length);
});

test('counts the newest run of each check, in any order', () => {
  assert.deepEqual(failedChecks([run('windows', 90, 'failure'), ...passing()]), ['windows: failure']);
  assert.deepEqual(failedChecks([...without('windows'), run('windows', 90), run('windows', 3, 'failure')]), []);
});

test('ignores a check of the same name from another app', () => {
  const other = { ...run('version', 90), app: { slug: 'something-else' } };
  assert.deepEqual(failedChecks([...without('version'), other]), ['version: missing']);
});

test('the command stops on empty input and passes on good input', () => {
  const call = (input) => spawnSync(process.execPath, [script], { input, encoding: 'utf8' });
  assert.equal(call('').status, 1);
  assert.equal(call(passing().map((item) => JSON.stringify(item)).join('\n')).status, 0);
});

test('the command waits for input that arrives late', async () => {
  const child = spawn(process.execPath, [script], { stdio: ['pipe', 'ignore', 'ignore'] });
  const done = new Promise((resolve) => child.on('close', resolve));
  setTimeout(() => child.stdin.end(passing().map((item) => JSON.stringify(item)).join('\n')), 300);
  assert.equal(await done, 0);
});
