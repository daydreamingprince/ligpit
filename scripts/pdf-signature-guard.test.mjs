import test from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const sourceRoot = join(root, 'src-tauri', 'src');

const withoutComments = (source) =>
  source.replace(/\/\*[\s\S]*?\*\//g, '').replace(/\/\/[^\n]*/g, '');

test('PDF signature checks do not call the unsafe byte_range helper', () => {
  const files = readdirSync(sourceRoot, { recursive: true })
    .filter((path) => path.endsWith('.rs'))
    .sort();
  const calls = [];
  for (const file of files) {
    const source = readFileSync(join(sourceRoot, file), 'utf8');
    if (/\bbyte_range\s*\(/.test(withoutComments(source))) {
      calls.push(file);
    }
  }
  assert.deepEqual(
    calls,
    [],
    `PdfSignature::byte_range() is unsafe; use PdfSignature::bytes() instead (found in: ${calls.join(', ')})`,
  );
});
