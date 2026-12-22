#!/usr/bin/env node
// Fetches the pinned PDFium archive at build time, verifies its SHA-256 before
// touching or extracting it, and extracts only the dynamic library for the
// build target. Runtime code never calls this script or the network.

import { createHash, randomBytes } from 'node:crypto';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gunzipSync } from 'node:zlib';
import process from 'node:process';

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const DEFAULT_MANIFEST = join(REPO_ROOT, 'src-tauri', 'pdfium-checksums.json');
const DEFAULT_CACHE_DIR = join(REPO_ROOT, 'src-tauri', 'target', 'pdfium-cache');
const DEFAULT_OUT_DIR = join(REPO_ROOT, 'src-tauri', 'resources', 'pdfium');
const MAX_ARCHIVE_EXTRACTED_BYTES = 256 * 1024 * 1024;

function hostTarget() {
  if (process.platform === 'darwin' && process.arch === 'arm64') {
    return 'aarch64-apple-darwin';
  }
  if (process.platform === 'darwin' && process.arch === 'x64') {
    return 'x86_64-apple-darwin';
  }
  if (process.platform === 'win32' && process.arch === 'x64') {
    return 'x86_64-pc-windows-msvc';
  }
  return null;
}

function parseArgs(argv) {
  const options = {
    manifest: DEFAULT_MANIFEST,
    cacheDir: DEFAULT_CACHE_DIR,
    outDir: DEFAULT_OUT_DIR,
    target: process.env.TARGET || hostTarget(),
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    const next = () => {
      index += 1;
      if (index >= argv.length) throw new Error(`missing value for ${arg}`);
      return argv[index];
    };
    if (arg === '--target') options.target = next();
    else if (arg === '--manifest') options.manifest = resolve(next());
    else if (arg === '--cache-dir') options.cacheDir = resolve(next());
    else if (arg === '--out-dir') options.outDir = resolve(next());
    else throw new Error(`unknown argument: ${arg}`);
  }
  if (!options.target) {
    throw new Error(
      'cannot determine the build target; pass --target with a supported Rust target triple',
    );
  }
  return options;
}

function sha256(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

function readManifest(path) {
  let manifest;
  try {
    manifest = JSON.parse(readFileSync(path, 'utf8'));
  } catch (error) {
    throw new Error(`cannot read PDFium manifest ${path}: ${error.message}`);
  }
  const targets = manifest && manifest.targets;
  if (!targets || typeof targets !== 'object') {
    throw new Error(`PDFium manifest ${path} has no targets object`);
  }
  return manifest;
}

function selectTarget(manifest, target, manifestPath) {
  const entry = manifest.targets[target];
  if (!entry) {
    const supported = Object.keys(manifest.targets).sort().join(', ');
    throw new Error(
      `no PDFium archive is pinned for target ${target} (supported: ${supported})`,
    );
  }
  for (const field of ['archive', 'url', 'sha256', 'library', 'output']) {
    if (typeof entry[field] !== 'string' || entry[field].trim() === '') {
      throw new Error(`PDFium manifest ${manifestPath} is missing ${field} for ${target}`);
    }
  }
  if (
    entry.archive.includes('/') ||
    entry.archive.includes('\\') ||
    entry.archive.includes('..')
  ) {
    throw new Error(`invalid PDFium archive name ${entry.archive}`);
  }
  if (!/^[0-9a-f]{64}$/i.test(entry.sha256)) {
    throw new Error(`invalid PDFium SHA-256 for ${target}: ${entry.sha256}`);
  }
  if (!entry.url.startsWith('https://')) {
    throw new Error(`PDFium URL for ${target} must use https: ${entry.url}`);
  }
  return entry;
}

async function verifiedArchive(entry, cacheDir) {
  mkdirSync(cacheDir, { recursive: true });
  const archivePath = join(cacheDir, entry.archive);
  if (existsSync(archivePath)) {
    const cached = readFileSync(archivePath);
    const actual = sha256(cached);
    if (actual !== entry.sha256.toLowerCase()) {
      throw new Error(
        `PDFium archive checksum mismatch for ${entry.archive}: expected ${entry.sha256.toLowerCase()}, got ${actual}. Delete the cached file and retry.`,
      );
    }
    return cached;
  }

  let response;
  try {
    response = await fetch(entry.url, { redirect: 'follow' });
  } catch (error) {
    const reason = error && error.cause && error.cause.message ? error.cause.message : error.message;
    throw new Error(
      `Failed to download PDFium archive from ${entry.url}: ${reason}. Check your network connection and retry.`,
    );
  }
  if (!response.ok) {
    throw new Error(
      `Failed to download PDFium archive from ${entry.url}: HTTP ${response.status} ${response.statusText}.`,
    );
  }
  let bytes;
  try {
    bytes = Buffer.from(await response.arrayBuffer());
  } catch (error) {
    throw new Error(
      `Failed to download PDFium archive from ${entry.url}: ${error.message}. Check your network connection and retry.`,
    );
  }
  const actual = sha256(bytes);
  if (actual !== entry.sha256.toLowerCase()) {
    throw new Error(
      `Downloaded PDFium archive checksum mismatch for ${entry.archive}: expected ${entry.sha256.toLowerCase()}, got ${actual}. Refusing to extract it.`,
    );
  }
  const tempPath = join(
    cacheDir,
    `.${entry.archive}.download-${process.pid}-${randomBytes(4).toString('hex')}`,
  );
  try {
    writeFileSync(tempPath, bytes);
    renameSync(tempPath, archivePath);
  } catch (error) {
    rmSync(tempPath, { force: true });
    throw new Error(`Failed to store PDFium archive in ${cacheDir}: ${error.message}`);
  }
  return bytes;
}

function readStringField(bytes, start, length) {
  let end = start;
  const limit = start + length;
  while (end < limit && bytes[end] !== 0) end += 1;
  return bytes.subarray(start, end).toString('utf8');
}

function validateEntryName(rawName) {
  if (!rawName || rawName.includes('\0')) {
    throw new Error('unsafe archive entry with an empty name');
  }
  if (
    rawName.startsWith('/') ||
    rawName.startsWith('\\') ||
    /^[A-Za-z]:/.test(rawName)
  ) {
    throw new Error(`unsafe archive entry with an absolute path: ${rawName}`);
  }
  const parts = rawName.split(/[\\/]+/);
  if (parts.some((part) => part === '..')) {
    throw new Error(`unsafe archive entry with a parent path: ${rawName}`);
  }
  const normalized = parts.filter((part) => part !== '' && part !== '.').join('/');
  if (!normalized) {
    throw new Error(`unsafe archive entry with an empty path: ${rawName}`);
  }
  return normalized;
}

function parseTar(tar, expectedLibrary) {
  let offset = 0;
  let library = null;
  const seen = new Set();
  while (offset + 512 <= tar.length) {
    const header = tar.subarray(offset, offset + 512);
    if (header.every((byte) => byte === 0)) break;

    const name = readStringField(header, 0, 100);
    const prefix = readStringField(header, 345, 155);
    const rawName = prefix ? `${prefix}/${name}` : name;
    const sizeText = readStringField(header, 124, 12).trim();
    if (!/^[0-7]*$/.test(sizeText)) {
      throw new Error(`invalid size field for archive entry ${rawName}`);
    }
    const size = sizeText ? Number.parseInt(sizeText, 8) : 0;
    if (!Number.isSafeInteger(size) || size < 0) {
      throw new Error(`invalid size field for archive entry ${rawName}`);
    }
    const type = String.fromCharCode(header[156] || 48);
    if (!['0', '\0', '5', '7'].includes(type)) {
      throw new Error(`unsupported archive entry type ${JSON.stringify(type)} for ${rawName}`);
    }
    const normalized = validateEntryName(rawName);
    if (seen.has(normalized)) {
      throw new Error(`duplicate archive entry: ${normalized}`);
    }
    seen.add(normalized);

    const dataStart = offset + 512;
    const dataEnd = dataStart + size;
    if (dataEnd > tar.length) {
      throw new Error(`truncated archive entry: ${rawName}`);
    }
    if (type !== '5' && normalized === expectedLibrary) {
      library = tar.subarray(dataStart, dataEnd);
    }
    offset = dataStart + Math.ceil(size / 512) * 512;
  }
  if (!library) {
    throw new Error(`archive does not contain the expected PDFium library ${expectedLibrary}`);
  }
  return library;
}

function extractLibrary(entry, archiveBytes) {
  let tar;
  try {
    tar = gunzipSync(archiveBytes, { maxOutputLength: MAX_ARCHIVE_EXTRACTED_BYTES });
  } catch (error) {
    throw new Error(`Failed to read PDFium archive ${entry.archive}: ${error.message}`);
  }
  return parseTar(tar, entry.library);
}

function writeLibrary(outDir, entry, library) {
  mkdirSync(outDir, { recursive: true });
  for (const stale of ['libpdfium.dylib', 'pdfium.dll']) {
    if (stale !== entry.output) rmSync(join(outDir, stale), { force: true });
  }
  const finalPath = join(outDir, entry.output);
  if (existsSync(finalPath) && statSync(finalPath).isFile()) {
    const existing = readFileSync(finalPath);
    if (existing.equals(library)) return finalPath;
  }
  const tempPath = join(
    outDir,
    `.${entry.output}.tmp-${process.pid}-${randomBytes(4).toString('hex')}`,
  );
  try {
    writeFileSync(tempPath, library);
    if (process.platform !== 'win32') chmodSync(tempPath, 0o755);
    if (existsSync(finalPath)) rmSync(finalPath, { force: true });
    renameSync(tempPath, finalPath);
  } catch (error) {
    rmSync(tempPath, { force: true });
    throw new Error(`Failed to write PDFium library to ${outDir}: ${error.message}`);
  }
  return finalPath;
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  const manifest = readManifest(options.manifest);
  const entry = selectTarget(manifest, options.target, options.manifest);
  const archiveBytes = await verifiedArchive(entry, options.cacheDir);
  const library = extractLibrary(entry, archiveBytes);
  writeLibrary(options.outDir, entry, library);
  console.log(
    `PDFium ${manifest.release ?? 'pinned'} ready for ${options.target} (${entry.output}, ${library.length} bytes)`,
  );
}

main().catch((error) => {
  console.error(`fetch-pdfium: ${error.message}`);
  process.exit(1);
});
