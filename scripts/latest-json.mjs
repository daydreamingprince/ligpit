#!/usr/bin/env node
// Builds and verifies latest.json for the updater from built release files and
// their signatures. Nothing here is signed by this script: it checks that the
// files and .sig files are present, match the tag/version/address, and that
// each signature names the version it was signed for before publishing.

import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';
import { isValidSemver } from './check-version.mjs';

export const REPOSITORY = 'daydreamingprince/ligpit';
export const RELEASE_DOWNLOAD_BASE = `https://github.com/${REPOSITORY}/releases/download`;
export const TARGETS = {
  darwin: 'darwin-aarch64',
  windows: 'windows-x86_64',
};
export const MAX_NOTES_BYTES = 20_000;

export class LatestJsonError extends Error {
  constructor(message) {
    super(message);
    this.name = 'LatestJsonError';
  }
}

function bytes(text) {
  return Buffer.byteLength(text, 'utf8');
}

export function safeFileName(name) {
  if (!/^[A-Za-z0-9._-]+$/.test(name) || name === '.' || name === '..') {
    throw new LatestJsonError(`unsafe release file name ${JSON.stringify(name)}`);
  }
  return name;
}

export function signatureVersion(signature) {
  if (typeof signature !== 'string' || signature.trim() === '') {
    throw new LatestJsonError('signature is empty');
  }
  let decoded;
  try {
    decoded = Buffer.from(signature.trim(), 'base64').toString('utf8');
  } catch {
    throw new LatestJsonError('signature is not valid base64');
  }
  const lines = decoded.split(/\r?\n/);
  if (!lines[0]?.startsWith('untrusted comment: signature')) {
    throw new LatestJsonError('signature is not a minisign signature');
  }
  const trusted = lines.find((line) => line.startsWith('trusted comment:'));
  if (!trusted) throw new LatestJsonError('signature has no trusted comment');
  const match = /(?:^|\t)version:([^\t]+)/.exec(trusted);
  if (!match) throw new LatestJsonError('signature does not name an app version');
  return match[1].trim();
}

export function findUpdateArtifacts(assetsDir) {
  let entries;
  try {
    entries = readdirSync(assetsDir, { withFileTypes: true })
      .filter((entry) => entry.isFile())
      .map((entry) => entry.name)
      .sort();
  } catch {
    throw new LatestJsonError(`cannot read release folder ${assetsDir}`);
  }
  const mac = entries.filter((name) => name.endsWith('.app.tar.gz'));
  const winZip = entries.filter((name) => name.endsWith('.nsis.zip'));
  const win = winZip.length > 0 ? winZip : entries.filter((name) => /-setup\.exe$/.test(name));
  if (mac.length !== 1) {
    throw new LatestJsonError(`expected one macOS .app.tar.gz update file, found ${mac.length}`);
  }
  if (win.length !== 1) {
    throw new LatestJsonError(`expected one Windows updater file (.nsis.zip or -setup.exe), found ${win.length}`);
  }
  const artifact = (name, target) => {
    safeFileName(name);
    const file = join(assetsDir, name);
    const sigPath = `${file}.sig`;
    if (!existsSync(sigPath)) {
      throw new LatestJsonError(`signature file ${basename(sigPath)} is missing for ${target}`);
    }
    const signature = readFileSync(sigPath, 'utf8').trim();
    signatureVersion(signature);
    if (!statSync(file).isFile() || statSync(file).size === 0) {
      throw new LatestJsonError(`update file ${name} is empty or missing`);
    }
    return { file: name, signature };
  };
  return {
    darwin: artifact(mac[0], TARGETS.darwin),
    windows: artifact(win[0], TARGETS.windows),
  };
}

export function validateNotes(notes) {
  if (typeof notes !== 'string' || notes.trim() === '') {
    throw new LatestJsonError('release notes are empty');
  }
  if (bytes(notes) > MAX_NOTES_BYTES) {
    throw new LatestJsonError(`release notes are longer than ${MAX_NOTES_BYTES} bytes`);
  }
  return notes;
}

export function validateDate(date) {
  if (typeof date !== 'string' || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/.test(date)) {
    throw new LatestJsonError('date must be an RFC 3339 date and time');
  }
  if (Number.isNaN(Date.parse(date))) throw new LatestJsonError('date is not a real date and time');
  return date;
}

export function buildLatestJson({ assetsDir, version, date, notes }) {
  if (!isValidSemver(version)) throw new LatestJsonError(`"${version}" is not a valid version`);
  const tag = `v${version}`;
  validateNotes(notes);
  validateDate(date);
  const artifacts = findUpdateArtifacts(assetsDir);
  const platform = (artifact, target) => {
    const signed = signatureVersion(artifact.signature);
    if (signed.replace(/^v/, '') !== version) {
      throw new LatestJsonError(
        `${target} signature is for version ${signed}, not ${version}`,
      );
    }
    return {
      url: `${RELEASE_DOWNLOAD_BASE}/${tag}/${safeFileName(artifact.file)}`,
      signature: artifact.signature,
    };
  };
  return {
    version,
    pub_date: date,
    notes,
    platforms: {
      [TARGETS.darwin]: platform(artifacts.darwin, TARGETS.darwin),
      [TARGETS.windows]: platform(artifacts.windows, TARGETS.windows),
    },
  };
}

export function verifyLatestJson(manifest, assetsDir, { version, tag = `v${version}` } = {}) {
  if (!manifest || typeof manifest !== 'object' || Array.isArray(manifest)) {
    throw new LatestJsonError('latest.json is not an object');
  }
  if (manifest.version !== version) {
    throw new LatestJsonError(`latest.json version is ${manifest.version}, expected ${version}`);
  }
  validateDate(manifest.pub_date);
  validateNotes(manifest.notes);
  if (!manifest.platforms || typeof manifest.platforms !== 'object') {
    throw new LatestJsonError('latest.json has no platforms');
  }
  const keys = Object.keys(manifest.platforms).sort();
  if (JSON.stringify(keys) !== JSON.stringify(Object.values(TARGETS).sort())) {
    throw new LatestJsonError(`latest.json platforms are ${keys.join(', ')}, expected both Mac and Windows`);
  }
  const artifacts = findUpdateArtifacts(assetsDir);
  const expectedFile = (target) => {
    const entry = artifacts[target === TARGETS.darwin ? 'darwin' : 'windows'];
    return entry;
  };
  for (const [target, artifact] of Object.entries(manifest.platforms)) {
    const expected = expectedFile(target);
    if (!artifact || typeof artifact.url !== 'string' || typeof artifact.signature !== 'string') {
      throw new LatestJsonError(`latest.json ${target} entry is incomplete`);
    }
    const expectedUrl = `${RELEASE_DOWNLOAD_BASE}/${tag}/${expected.file}`;
    if (artifact.url !== expectedUrl) {
      throw new LatestJsonError(`${target} address is not ${expectedUrl}`);
    }
    if (artifact.signature.trim() !== expected.signature) {
      throw new LatestJsonError(`${target} signature does not match ${expected.file}.sig`);
    }
    const signed = signatureVersion(artifact.signature);
    if (signed.replace(/^v/, '') !== version) {
      throw new LatestJsonError(`${target} signature is for version ${signed}, not ${version}`);
    }
    const local = join(assetsDir, expected.file);
    if (!existsSync(local) || !statSync(local).isFile() || statSync(local).size === 0) {
      throw new LatestJsonError(`${target} file ${expected.file} is missing`);
    }
  }
  return true;
}

function parseArgs(argv) {
  const options = { assets: null, tag: null, version: null, notes: null, date: null, out: null, verify: false };
  const errors = [];
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const next = () => {
      i += 1;
      if (i >= argv.length) {
        errors.push(`${arg} requires a value`);
        return null;
      }
      return argv[i];
    };
    if (arg === '--verify') options.verify = true;
    else if (arg === '--assets') options.assets = next();
    else if (arg === '--tag') options.tag = next();
    else if (arg === '--version') options.version = next();
    else if (arg === '--notes') options.notes = next();
    else if (arg === '--date') options.date = next();
    else if (arg === '--out') options.out = next();
    else errors.push(`unknown argument: ${arg}`);
  }
  if (options.assets === null) errors.push('--assets <folder> is required');
  if (!options.verify) {
    if (options.tag === null && options.version === null) errors.push('--tag vX.Y.Z or --version X.Y.Z is required');
    if (options.notes === null) errors.push('--notes <file> is required');
    if (options.date === null) errors.push('--date <RFC3339> is required');
  }
  return { options, errors };
}

function main() {
  const { options, errors } = parseArgs(process.argv.slice(2));
  if (errors.length > 0) {
    for (const error of errors) console.error(`latest-json: ${error}`);
    console.error('usage: node scripts/latest-json.mjs --assets <folder> --tag vX.Y.Z --notes <file> --date <RFC3339> [--out latest.json] [--verify]');
    process.exit(2);
  }
  const assetsDir = resolve(options.assets);
  const out = options.out ? resolve(options.out) : join(assetsDir, 'latest.json');
  try {
    if (options.verify) {
      const manifest = JSON.parse(readFileSync(out, 'utf8'));
      const version = options.version ?? options.tag?.replace(/^v/, '') ?? manifest.version;
      verifyLatestJson(manifest, assetsDir, { version, tag: `v${version}` });
      console.log(`latest.json verified for ${version}`);
      return;
    }
    const version = options.version ?? options.tag.replace(/^v|^V/, '');
    if (options.tag !== null && options.tag.replace(/^v/, '') !== version) {
      throw new LatestJsonError('--tag and --version disagree');
    }
    const notes = readFileSync(resolve(options.notes), 'utf8');
    const manifest = buildLatestJson({ assetsDir, version, date: options.date, notes });
    writeFileSync(out, `${JSON.stringify(manifest, null, 2)}\n`);
    const written = JSON.parse(readFileSync(out, 'utf8'));
    verifyLatestJson(written, assetsDir, { version, tag: `v${version}` });
    console.log(`wrote and verified ${out} for ${version}`);
  } catch (error) {
    console.error(`latest-json: ${error.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
