import test from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const site = resolve(dirname(fileURLToPath(import.meta.url)), '..', 'site', 'public');

test("help says the search index holds your papers' words", () => {
  const help = readFileSync(join(site, 'help', 'index.html'), 'utf8');
  const remove = help.match(/<article id="remove"[\s\S]*?<\/article>/)[0];
  assert.match(remove, /search index, which holds the words read from your papers/);
  for (const place of ['Application Support', '%APPDATA%', 'Caches', 'WebKit', '%LOCALAPPDATA%']) {
    assert.ok(remove.includes(place), place);
  }
});

test('no published page says approval is pending', () => {
  const pages = readdirSync(site, { recursive: true }).filter((path) => path.endsWith('.html'));
  assert.ok(pages.length > 0);
  for (const page of pages) {
    assert.doesNotMatch(readFileSync(join(site, page), 'utf8'), /approval:?\s+pending/i, page);
  }
});

test('CI checks the What\'s new page is current', () => {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
  const ci = readFileSync(join(root, '.github', 'workflows', 'ci.yml'), 'utf8');
  const versionJob = ci.slice(ci.indexOf('  version:'), ci.indexOf('  macos:'));
  assert.match(versionJob, /node site\/changelog\.mjs --check/);
  assert.match(versionJob, /fetch-depth: 0/);
});


test('the Get page does not say Ligpit never goes online and says the update truth plainly', () => {
  const get = readFileSync(join(site, 'get', 'index.html'), 'utf8');
  assert.doesNotMatch(get, /Ligpit itself never goes online/i);
  assert.ok(get.includes('Your papers are never sent anywhere. Ligpit goes online only to look for a new version, and only if you allow it.'));
});
