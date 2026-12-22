#!/usr/bin/env node
// Writes or verifies a SHA256SUMS.txt file for release downloads.

import { createHash } from 'node:crypto';
import {
  closeSync,
  openSync,
  readFileSync,
  readSync,
  readdirSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';

const CHUNK_BYTES = 1024 * 1024;
const LINE_PATTERN = /^([0-9a-fA-F]{64}) [ *](.+)$/;

export class Sha256SumsError extends Error {
  constructor(message) {
    super(message);
    this.name = 'Sha256SumsError';
  }
}

export function sha256File(path) {
  const hash = createHash('sha256');
  const buffer = Buffer.allocUnsafe(CHUNK_BYTES);
  const fd = openSync(path, 'r');
  try {
    for (;;) {
      const bytes = readSync(fd, buffer, 0, buffer.length, null);
      if (bytes === 0) break;
      hash.update(buffer.subarray(0, bytes));
    }
  } finally {
    closeSync(fd);
  }
  return hash.digest('hex');
}

function collectFiles(dir, excluded, prefix, files) {
  const entries = readdirSync(dir, { withFileTypes: true }).sort((a, b) =>
    a.name < b.name ? -1 : a.name > b.name ? 1 : 0,
  );
  for (const entry of entries) {
    const full = join(dir, entry.name);
    if (resolve(full) === excluded) continue;
    const rel = prefix === '' ? entry.name : `${prefix}/${entry.name}`;
    if (entry.isDirectory()) {
      collectFiles(full, excluded, rel, files);
    } else if (entry.isFile()) {
      files.push({ full, rel });
    }
  }
}

export function writeSha256Sums(dir, options = {}) {
  const root = resolve(dir);
  let stats;
  try {
    stats = statSync(root);
  } catch {
    throw new Sha256SumsError(`cannot read folder ${root}`);
  }
  if (!stats.isDirectory()) {
    throw new Sha256SumsError(`${root} is not a folder`);
  }
  const output = options.output
    ? resolve(options.output)
    : join(root, 'SHA256SUMS.txt');
  const files = [];
  collectFiles(root, output, '', files);
  if (files.length === 0) {
    throw new Sha256SumsError(`no files to checksum in ${root}`);
  }
  files.sort((a, b) => (a.rel < b.rel ? -1 : a.rel > b.rel ? 1 : 0));
  const lines = files.map((file) => `${sha256File(file.full)}  ${file.rel}`);
  writeFileSync(output, `${lines.join('\n')}\n`);
  return { output, entries: lines.length };
}

function safeRelativePath(raw, lineNo) {
  if (
    raw.length === 0 ||
    raw.includes('\0') ||
    raw.includes('\\') ||
    raw.startsWith('/') ||
    /^[A-Za-z]:/.test(raw)
  ) {
    throw new Sha256SumsError(`line ${lineNo}: unsafe checksum path ${JSON.stringify(raw)}`);
  }
  const parts = raw.split('/');
  if (parts.some((part) => part === '' || part === '.' || part === '..')) {
    throw new Sha256SumsError(`line ${lineNo}: unsafe checksum path ${JSON.stringify(raw)}`);
  }
  return raw;
}

export function verifySha256Sums(
  dir,
  checksumFile = join(resolve(dir), 'SHA256SUMS.txt'),
) {
  const root = resolve(dir);
  let text;
  try {
    text = readFileSync(checksumFile, 'utf8');
  } catch {
    throw new Sha256SumsError(`cannot read checksum file ${checksumFile}`);
  }
  const lines = text.split(/\r?\n/);
  if (lines.length > 0 && lines[lines.length - 1] === '') lines.pop();
  if (lines.length === 0) {
    throw new Sha256SumsError(`checksum file ${checksumFile} is empty`);
  }
  const seen = new Set();
  const entries = [];
  for (let index = 0; index < lines.length; index += 1) {
    const lineNo = index + 1;
    const match = LINE_PATTERN.exec(lines[index]);
    if (!match) {
      throw new Sha256SumsError(`line ${lineNo}: not a SHA-256 checksum line`);
    }
    const rel = safeRelativePath(match[2], lineNo);
    if (seen.has(rel)) {
      throw new Sha256SumsError(`line ${lineNo}: duplicate checksum entry ${rel}`);
    }
    seen.add(rel);
    entries.push({ expected: match[1].toLowerCase(), rel });
  }

  const errors = [];
  for (const entry of entries) {
    const full = join(root, ...entry.rel.split('/'));
    let actual;
    try {
      const stats = statSync(full);
      if (!stats.isFile()) {
        errors.push(`${entry.rel}: not a regular file`);
        continue;
      }
      actual = sha256File(full);
    } catch (error) {
      if (error && error.code === 'ENOENT') {
        errors.push(`${entry.rel}: file is missing`);
      } else {
        errors.push(`${entry.rel}: cannot read (${error.message})`);
      }
      continue;
    }
    if (actual !== entry.expected) {
      errors.push(
        `${entry.rel}: checksum mismatch (expected ${entry.expected}, got ${actual})`,
      );
    }
  }
  return { ok: errors.length === 0, checked: entries.length, errors };
}

function parseArgs(argv) {
  const options = { verify: false, dir: null };
  const errors = [];
  for (const arg of argv) {
    if (arg === '--verify') {
      options.verify = true;
    } else if (arg.startsWith('-')) {
      errors.push(`unknown option: ${arg}`);
    } else if (options.dir === null) {
      options.dir = resolve(arg);
    } else {
      errors.push(`unexpected argument: ${arg}`);
    }
  }
  if (options.dir === null) errors.push('a folder is required');
  return { options, errors };
}

function main() {
  const { options, errors } = parseArgs(process.argv.slice(2));
  if (errors.length > 0) {
    for (const error of errors) console.error(`sha256sums: ${error}`);
    console.error('usage: node scripts/sha256sums.mjs [--verify] <folder>');
    process.exit(2);
  }
  try {
    if (options.verify) {
      const result = verifySha256Sums(options.dir);
      if (!result.ok) {
        for (const error of result.errors) console.error(`sha256sums: ${error}`);
        process.exit(1);
      }
      const noun = result.checked === 1 ? 'file' : 'files';
      console.log(`checked ${result.checked} ${noun}`);
    } else {
      const result = writeSha256Sums(options.dir);
      const noun = result.entries === 1 ? 'file' : 'files';
      console.log(`wrote ${result.output} for ${result.entries} ${noun}`);
    }
  } catch (error) {
    console.error(`sha256sums: ${error.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
