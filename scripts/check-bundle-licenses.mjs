#!/usr/bin/env node
// Compares the license and notice files installed inside a Ligpit bundle (or
// installed Windows folder) with the source tree, so missing, old or extra
// third-party notices stop the release.

import { readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';

function walkFiles(root, prefix = '') {
  const out = [];
  const entries = readdirSync(root, { withFileTypes: true }).sort((a, b) =>
    a.name < b.name ? -1 : a.name > b.name ? 1 : 0,
  );
  for (const entry of entries) {
    const rel = prefix === '' ? entry.name : `${prefix}/${entry.name}`;
    const full = join(root, entry.name);
    if (entry.isSymbolicLink()) {
      out.push({ rel, error: 'is a symbolic link' });
    } else if (entry.isDirectory()) {
      out.push(...walkFiles(full, rel));
    } else if (entry.isFile()) {
      out.push({ rel, full });
    } else {
      out.push({ rel, error: 'is not a regular file or folder' });
    }
  }
  return out;
}

export function expectedBundleLicenses(root) {
  const source = resolve(root);
  const files = new Map([
    ['LICENSE', join(source, 'LICENSE')],
    ['THIRD_PARTY_NOTICES.md', join(source, 'docs', 'licenses', 'THIRD_PARTY_NOTICES.md')],
  ]);
  const pdfium = join(source, 'docs', 'licenses', 'native', 'pdfium');
  for (const entry of walkFiles(pdfium)) {
    if (entry.error) throw new Error(`source PDFium license folder ${entry.rel} ${entry.error}`);
    files.set(`pdfium/${entry.rel}`, entry.full);
  }
  return files;
}

export function compareBundleLicenses(installedDir, options = {}) {
  const root = resolve(options.root ?? resolve(dirname(fileURLToPath(import.meta.url)), '..'));
  const installed = resolve(installedDir);
  const errors = [];
  let expected;
  try {
    expected = expectedBundleLicenses(root);
  } catch (error) {
    return { ok: false, files: [], errors: [error.message] };
  }
  let actual = [];
  try {
    if (!statSync(installed).isDirectory()) {
      errors.push(`${installed} is not a folder`);
    } else {
      actual = walkFiles(installed);
    }
  } catch (error) {
    errors.push(`cannot read installed licenses folder ${installed}: ${error.message}`);
  }
  const actualFiles = new Map();
  for (const entry of actual) {
    if (entry.error) errors.push(`${entry.rel}: ${entry.error}`);
    else actualFiles.set(entry.rel, entry.full);
  }
  for (const [rel, sourcePath] of expected) {
    if (!actualFiles.has(rel)) {
      errors.push(`missing installed ${rel}`);
      continue;
    }
    try {
      const want = readFileSync(sourcePath);
      const got = readFileSync(actualFiles.get(rel));
      if (!want.equals(got)) errors.push(`installed ${rel} does not match the source`);
    } catch (error) {
      errors.push(`cannot compare ${rel}: ${error.message}`);
    }
  }
  for (const rel of actualFiles.keys()) {
    if (!expected.has(rel)) errors.push(`unexpected installed file ${rel}`);
  }
  return {
    ok: errors.length === 0,
    files: [...actualFiles.keys()].sort(),
    errors,
  };
}

function main() {
  const args = process.argv.slice(2);
  let root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
  let installed = null;
  const errors = [];
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === '--root') {
      i += 1;
      if (i >= args.length) errors.push('--root requires a value');
      else root = resolve(args[i]);
    } else if (args[i].startsWith('-')) {
      errors.push(`unknown option: ${args[i]}`);
    } else if (installed === null) {
      installed = resolve(args[i]);
    } else {
      errors.push(`unexpected argument: ${args[i]}`);
    }
  }
  if (installed === null) errors.push('an installed licenses folder is required');
  if (errors.length > 0) {
    for (const error of errors) console.error(`check-bundle-licenses: ${error}`);
    console.error('usage: node scripts/check-bundle-licenses.mjs [--root repo] <installed licenses folder>');
    process.exit(2);
  }
  const result = compareBundleLicenses(installed, { root });
  if (!result.ok) {
    for (const error of result.errors) console.error(`Release stopped: installed licenses: ${error}`);
    process.exit(1);
  }
  console.log(`installed licenses and notices match the source (${result.files.length} files)`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
