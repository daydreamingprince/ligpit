// The download links and file names on the Get page carry the version in
// tauri.conf.json. Needs no browser.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
const html = read('../site/public/get/index.html');
const { version } = JSON.parse(read('../src-tauri/tauri.conf.json'));

test('download links match the app version', () => {
  const links = [...html.matchAll(/href="[^"]*\/releases\/download\/([^"]*)"/g)].map((m) => m[1]);
  const expected = [`Ligpit_${version}_aarch64.dmg`, `Ligpit_${version}_x64-setup.exe`, 'SHA256SUMS.txt'];
  assert.deepEqual(
    [...new Set(links)].sort(),
    expected.map((file) => `v${version}/${file}`).sort(),
  );
});

test('file names in the check commands match the app version', () => {
  const versions = [...html.matchAll(/Ligpit_([^_"<\s]+)_(?:aarch64|x64)/g)].map((m) => m[1]);
  assert.ok(versions.length > 0);
  assert.deepEqual([...new Set(versions)], [version]);
});
