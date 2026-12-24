// The app is built and tested on macOS and Windows. Both build jobs already
// install Node packages, so both run the full maintenance script test suite.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const ci = readFileSync(join(root, '.github', 'workflows', 'ci.yml'), 'utf8');

function job(name, next) {
  const start = ci.indexOf(`  ${name}:`);
  assert.ok(start >= 0, `${name} job exists`);
  const end = next === null ? ci.length : ci.indexOf(`  ${next}:`, start);
  assert.ok(end > start, `${name} job ends before ${next}`);
  return ci.slice(start, end);
}

test('macOS and Windows both run all maintenance script tests through npm', () => {
  for (const [name, text] of [
    ['macos', job('macos', 'windows')],
    ['windows', job('windows', null)],
  ]) {
    assert.match(
      text,
      /^\s+- name: Test maintenance scripts\n\s+run: npm run test:scripts\s*$/m,
      `${name} runs npm run test:scripts`,
    );
    assert.doesNotMatch(
      text,
      /node (?:--test\s+)?scripts\/[^\s]*\.test\.mjs/,
      `${name} does not repeat individual script tests by name`,
    );
  }
});
