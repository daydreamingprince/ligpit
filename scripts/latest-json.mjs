#!/usr/bin/env node
// Builds and verifies latest.json for the updater from built release files and
// their signatures. Nothing here is signed by this script: it checks that the
// files and .sig files are present, have the expected names and sizes, match
// the tag/version/address, and that each signature names and signs that file
// (with the app public key when one is given) before publishing.

import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';
import { isValidSemver } from './check-version.mjs';
import { signatureVersion as minisignVersion, parseSignature, verifySignature } from './minisign.mjs';
import { readUpdateConfigKey } from './check-update-key.mjs';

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

export function expectedUpdaterFile(version, target) {
  if (!isValidSemver(version)) {
    throw new LatestJsonError(`"${version}" is not a valid version`);
  }
  return target === TARGETS.darwin
    ? `Ligpit_${version}_aarch64.app.tar.gz`
    : `Ligpit_${version}_x64-setup.exe`;
}

export function signatureVersion(signature) {
  try {
    return minisignVersion(signature);
  } catch (error) {
    throw new LatestJsonError(error.message);
  }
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
  const win = entries.filter((name) => /-setup\.exe$/.test(name));
  if (mac.length !== 1) {
    throw new LatestJsonError(`expected one macOS .app.tar.gz update file, found ${mac.length}`);
  }
  if (win.length !== 1) {
    throw new LatestJsonError(`expected one Windows updater file (-setup.exe), found ${win.length}`);
  }
  const artifact = (name, target) => {
    safeFileName(name);
    const file = join(assetsDir, name);
    const sigPath = `${file}.sig`;
    if (!existsSync(sigPath)) {
      throw new LatestJsonError(`signature file ${basename(sigPath)} is missing for ${target}`);
    }
    const signature = readFileSync(sigPath, 'utf8').trim();
    let parsed;
    try {
      parsed = parseSignature(signature, `${basename(sigPath)}`);
    } catch (error) {
      throw new LatestJsonError(error.message);
    }
    if (parsed.file === null) {
      throw new LatestJsonError(`signature file ${basename(sigPath)} does not name the file it signed`);
    }
    if (parsed.file !== basename(file)) {
      throw new LatestJsonError(
        `signature file ${basename(sigPath)} belongs to another file (${parsed.file}), not ${name}`,
      );
    }
    if (!existsSync(file) || !statSync(file).isFile() || statSync(file).size === 0) {
      throw new LatestJsonError(`update file ${name} is empty or missing`);
    }
    return {
      file: name,
      signature,
      signatureFile: sigPath,
      signatureInfo: parsed,
      size: statSync(file).size,
    };
  };
  return {
    darwin: artifact(mac[0], TARGETS.darwin),
    windows: artifact(win[0], TARGETS.windows),
  };
}

function checkExpectedName(artifact, version, target) {
  const expected = expectedUpdaterFile(version, target);
  if (artifact.file !== expected) {
    throw new LatestJsonError(
      `${target} updater file is ${artifact.file}, expected ${expected}`,
    );
  }
}

function verifyArtifactSignature(artifact, options) {
  if (!options.pubkey) return;
  try {
    verifySignature({
      pubkey: options.pubkey,
      signature: artifact.signature,
      filePath: join(options.assetsDir, artifact.file),
      filename: artifact.file,
      version: options.version,
      source: `${artifact.file}.sig`,
    });
  } catch (error) {
    throw new LatestJsonError(`${artifact.file}: ${error.message}`);
  }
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

export function buildLatestJson({ assetsDir, version, date, notes, pubkey = null }) {
  if (!isValidSemver(version)) throw new LatestJsonError(`"${version}" is not a valid version`);
  const tag = `v${version}`;
  validateNotes(notes);
  validateDate(date);
  const artifacts = findUpdateArtifacts(assetsDir);
  const platform = (artifact, target) => {
    checkExpectedName(artifact, version, target);
    if (artifact.signatureInfo.version.replace(/^v/, '') !== version) {
      throw new LatestJsonError(
        `${target} signature is for version ${artifact.signatureInfo.version}, not ${version}`,
      );
    }
    verifyArtifactSignature(artifact, { assetsDir, version, pubkey });
    return {
      url: `${RELEASE_DOWNLOAD_BASE}/${tag}/${safeFileName(artifact.file)}`,
      signature: artifact.signature,
      size: artifact.size,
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

export function verifyLatestJson(manifest, assetsDir, { version, tag = `v${version}`, pubkey = null } = {}) {
  if (!isValidSemver(version)) throw new LatestJsonError(`"${version}" is not a valid version`);
  if (tag !== `v${version}`) {
    throw new LatestJsonError(`tag ${tag} does not match version ${version}`);
  }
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
  for (const [target, artifact] of Object.entries(manifest.platforms)) {
    const expected = target === TARGETS.darwin ? artifacts.darwin : artifacts.windows;
    checkExpectedName(expected, version, target);
    if (!artifact || typeof artifact.url !== 'string' || typeof artifact.signature !== 'string' || typeof artifact.size !== 'number') {
      throw new LatestJsonError(`latest.json ${target} entry is incomplete`);
    }
    const expectedUrl = `${RELEASE_DOWNLOAD_BASE}/${tag}/${expected.file}`;
    if (artifact.url !== expectedUrl) {
      throw new LatestJsonError(`${target} address is not ${expectedUrl}`);
    }
    if (artifact.signature.trim() !== expected.signature) {
      throw new LatestJsonError(`${target} signature does not match ${expected.file}.sig`);
    }
    if (artifact.size !== expected.size) {
      throw new LatestJsonError(`${target} size is ${artifact.size}, expected ${expected.size}`);
    }
    if (expected.signatureInfo.version.replace(/^v/, '') !== version) {
      throw new LatestJsonError(
        `${target} signature is for version ${expected.signatureInfo.version}, not ${version}`,
      );
    }
    verifyArtifactSignature(expected, { assetsDir, version, pubkey });
    const local = join(assetsDir, expected.file);
    if (!existsSync(local) || !statSync(local).isFile() || statSync(local).size !== artifact.size) {
      throw new LatestJsonError(`${target} file ${expected.file} is missing or changed size`);
    }
  }
  return true;
}

function resolvePubkey(options, errors) {
  if (options.pubkey !== null && options.pubkeyFile !== null) {
    errors.push('use only one of --pubkey and --pubkey-file');
    return null;
  }
  if (options.pubkeyFile !== null) {
    const path = resolve(options.pubkeyFile);
    try {
      if (path.endsWith('.json')) {
        return readUpdateConfigKey(path);
      }
      const raw = readFileSync(path, 'utf8').trim();
      if (raw.startsWith('{')) {
        return readUpdateConfigKey(path);
      }
      if (!raw || raw === 'LIGPIT_UPDATE_PUBLIC_KEY_NOT_SET') {
        throw new Error('the public key file is empty or still the placeholder');
      }
      return raw;
    } catch (error) {
      errors.push(`public key: ${error.message}`);
      return null;
    }
  }
  return options.pubkey !== null ? options.pubkey.trim() : null;
}

function parseArgs(argv) {
  const options = {
    assets: null, tag: null, version: null, notes: null, date: null, out: null,
    verify: false, pubkey: null, pubkeyFile: null,
  };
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
    else if (arg === '--pubkey') options.pubkey = next();
    else if (arg === '--pubkey-file') options.pubkeyFile = next();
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
    console.error('usage: node scripts/latest-json.mjs --assets <folder> --tag vX.Y.Z --notes <file> --date <RFC3339> [--out latest.json] [--pubkey-file <config-or-pub>] [--verify]');
    process.exit(2);
  }
  const assetsDir = resolve(options.assets);
  const out = options.out ? resolve(options.out) : join(assetsDir, 'latest.json');
  const pubkey = resolvePubkey(options, errors);
  if (errors.length > 0) {
    for (const error of errors) console.error(`latest-json: ${error}`);
    process.exit(2);
  }
  try {
    if (options.verify) {
      const manifest = JSON.parse(readFileSync(out, 'utf8'));
      const version = options.version ?? (options.tag !== null ? options.tag.replace(/^[vV]/, '') : null) ?? manifest.version;
      if (options.tag !== null && options.tag !== `v${version}`) {
        throw new LatestJsonError(`tag ${options.tag} does not match version ${version}`);
      }
      verifyLatestJson(manifest, assetsDir, { version, tag: `v${version}`, pubkey });
      console.log(`latest.json verified for ${version}`);
      return;
    }
    const version = options.version ?? options.tag.replace(/^v|^V/, '');
    if (options.tag !== null && options.tag.replace(/^v/, '') !== version) {
      throw new LatestJsonError('--tag and --version disagree');
    }
    const notes = readFileSync(resolve(options.notes), 'utf8');
    const manifest = buildLatestJson({ assetsDir, version, date: options.date, notes, pubkey });
    writeFileSync(out, `${JSON.stringify(manifest, null, 2)}\n`);
    const written = JSON.parse(readFileSync(out, 'utf8'));
    verifyLatestJson(written, assetsDir, { version, tag: `v${version}`, pubkey });
    console.log(`wrote and verified ${out} for ${version}`);
  } catch (error) {
    console.error(`latest-json: ${error.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
