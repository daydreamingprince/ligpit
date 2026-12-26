#!/usr/bin/env node
// Checks that every file that carries the Ligpit version agrees on one
// semantic version and validates CHANGELOG.md when it is present. With
// --tag vX.Y.Z it also checks the tag and that the changelog has that version.

import { existsSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';
import { parseChangelog } from './changelog.mjs';

const SEMVER_PATTERN =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$/;

export function isValidSemver(version) {
  return typeof version === 'string' && SEMVER_PATTERN.test(version);
}

function readText(root, relativePath, errors) {
  try {
    return readFileSync(join(root, relativePath), 'utf8');
  } catch (error) {
    if (error && error.code === 'ENOENT') {
      errors.push(`${relativePath} is missing`);
    } else {
      errors.push(`${relativePath} could not be read: ${error.message}`);
    }
    return null;
  }
}

function readJson(root, relativePath, errors) {
  const raw = readText(root, relativePath, errors);
  if (raw === null) return null;
  try {
    return JSON.parse(raw);
  } catch (error) {
    errors.push(`${relativePath} is not valid JSON: ${error.message}`);
    return null;
  }
}

function cargoPackageVersion(raw) {
  let inPackage = false;
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    if (trimmed.startsWith('[')) {
      inPackage = trimmed === '[package]';
      continue;
    }
    if (!inPackage) continue;
    const match = /^version\s*=\s*(?:"([^"]*)"|'([^']*)')/.exec(trimmed);
    if (match) return match[1] ?? match[2] ?? '';
  }
  return null;
}

function cargoLockVersion(raw, packageName) {
  const blocks = raw.split(/^\[\[package\]\]\s*$/m).slice(1);
  for (const block of blocks) {
    const name = /^name\s*=\s*"([^"]*)"/m.exec(block);
    if (!name || name[1] !== packageName) continue;
    const version = /^version\s*=\s*"([^"]*)"/m.exec(block);
    return version ? version[1] : '';
  }
  return null;
}

function changelogHasVersion(raw, version) {
  const escaped = version.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  const heading = new RegExp(
    `^#{1,6}\\s*\\[?v?${escaped}\\]?(?:\\s|$|[-–—:(])`,
    'm',
  );
  return heading.test(raw);
}

function checkChangelogParse(raw, errors) {
  try {
    parseChangelog(raw);
  } catch (error) {
    errors.push(`CHANGELOG.md ${error.message}`);
  }
}

const SEMVER_TOKEN =
  /(?<![\d.])(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?!\d)(?!\.\d)/g;

export const PUBLIC_VERSION_PLACES = [
  { path: 'README.md', kind: 'semver' },
  { path: 'docs/install.md', kind: 'semver' },
  { path: 'site/public/index.html', kind: 'semver' },
  { path: 'site/public/get/index.html', kind: 'semver' },
  { path: 'site/public/help/index.html', kind: 'semver' },
  { path: 'site/check-get.mjs', kind: 'get-page' },
  { path: '.github/ISSUE_TEMPLATE/bug.yml', kind: 'semver' },
  { path: '.github/ISSUE_TEMPLATE/idea.yml', kind: 'semver' },
  { path: 'e2e/about.e2e.ts', kind: 'about-test' },
];

function versionTokens(text, kind) {
  if (kind === 'semver') return [...text.matchAll(SEMVER_TOKEN)].map((match) => match[0]);
  if (kind === 'get-page') {
    return [
      ...[...text.matchAll(/Ligpit_([^_'"`\s]+)_(?:aarch64|x64)/g)].map((match) => match[1].replace(/\\\./g, '.')),
      ...[...text.matchAll(/download\/v([^/'"`]+)\//g)].map((match) => match[1]),
    ];
  }
  return [...text.matchAll(/toContainText\('(?:You have version |Version )([^']+)'\)/g)].map((match) => match[1]);
}

export function checkPublicVersionPlaces(root, version, errors) {
  for (const place of PUBLIC_VERSION_PLACES) {
    const raw = readText(root, place.path, errors);
    if (raw === null) continue;
    const tokens = versionTokens(raw, place.kind);
    if (tokens.length === 0) {
      errors.push(`${place.path} has no version to check`);
      continue;
    }
    for (const token of tokens) {
      if (token !== version) {
        errors.push(`${place.path} has version ${token}, expected ${version}`);
      }
    }
  }
}

export function checkVersion(root, options = {}) {
  const errors = [];
  const sources = [];

  const packageJson = readJson(root, 'package.json', errors);
  if (packageJson !== null) {
    if (typeof packageJson.version === 'string') {
      sources.push({ label: 'package.json version', value: packageJson.version });
    } else {
      errors.push('package.json has no string version field');
    }
  }

  const packageLock = readJson(root, 'package-lock.json', errors);
  if (packageLock !== null) {
    if (typeof packageLock.version === 'string') {
      sources.push({ label: 'package-lock.json version', value: packageLock.version });
    } else {
      errors.push('package-lock.json has no string version field');
    }
    const rootPackage = packageLock.packages && packageLock.packages[''];
    if (rootPackage && typeof rootPackage.version === 'string') {
      sources.push({
        label: 'package-lock.json packages[""].version',
        value: rootPackage.version,
      });
    } else if (packageLock.packages !== undefined) {
      errors.push('package-lock.json packages[""] has no string version field');
    }
  }

  const cargoToml = readText(root, 'src-tauri/Cargo.toml', errors);
  if (cargoToml !== null) {
    const version = cargoPackageVersion(cargoToml);
    if (version === null) {
      errors.push('src-tauri/Cargo.toml [package] has no version');
    } else {
      sources.push({ label: 'src-tauri/Cargo.toml [package] version', value: version });
    }
  }

  const cargoLock = readText(root, 'src-tauri/Cargo.lock', errors);
  if (cargoLock !== null) {
    const version = cargoLockVersion(cargoLock, 'ligpit');
    if (version === null) {
      errors.push('src-tauri/Cargo.lock ligpit entry is missing');
    } else {
      sources.push({ label: 'src-tauri/Cargo.lock ligpit version', value: version });
    }
  }

  const tauriConfig = readJson(root, 'src-tauri/tauri.conf.json', errors);
  if (tauriConfig !== null) {
    if (typeof tauriConfig.version === 'string') {
      sources.push({ label: 'src-tauri/tauri.conf.json version', value: tauriConfig.version });
    } else {
      errors.push('src-tauri/tauri.conf.json has no string version field');
    }
  }

  for (const source of sources) {
    if (!isValidSemver(source.value)) {
      errors.push(
        `${source.label} "${source.value}" is not a valid semantic version`,
      );
    }
  }

  const validSources = sources.filter((source) => isValidSemver(source.value));
  const versions = new Map();
  for (const source of validSources) {
    if (!versions.has(source.value)) versions.set(source.value, []);
    versions.get(source.value).push(source.label);
  }

  let version = null;
  if (versions.size > 1) {
    const reference = sources.find((source) => source.label === 'package.json version');
    const expected = reference ? reference.value : validSources[0]?.value;
    version = expected;
    const mismatched = validSources.filter((source) => source.value !== expected);
    for (const source of mismatched) {
      const target = source.label === 'package.json version' ? 'the other files' : 'package.json';
      errors.push(
        `${source.label} is ${source.value}, expected ${expected} to match ${target}`,
      );
    }
  } else if (versions.size === 1) {
    version = [...versions.keys()][0];
  }

  if (version !== null) {
    checkPublicVersionPlaces(root, version, errors);
  }

  if (options.tag !== undefined) {
    const tag = String(options.tag);
    if (!tag.startsWith('v')) {
      errors.push(`tag ${tag} must start with "v"`);
    } else {
      const tagVersion = tag.slice(1);
      if (!isValidSemver(tagVersion)) {
        errors.push(`tag ${tag} is not a valid semantic version`);
      } else if (version !== null && tagVersion !== version) {
        errors.push(`tag ${tag} does not match version ${version}`);
      }

      const changelog = readText(root, 'CHANGELOG.md', errors);
      if (changelog !== null) {
        checkChangelogParse(changelog, errors);
        if (!changelogHasVersion(changelog, tagVersion)) {
          errors.push(`CHANGELOG.md has no entry for version ${tagVersion}`);
        }
      }
    }
  } else if (existsSync(join(root, 'CHANGELOG.md'))) {
    const changelog = readText(root, 'CHANGELOG.md', errors);
    if (changelog !== null) checkChangelogParse(changelog, errors);
  }

  return { ok: errors.length === 0, version, errors };
}

function parseArgs(argv) {
  const options = {};
  const errors = [];
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--tag') {
      const value = argv[i + 1];
      if (value === undefined || value.startsWith('--')) {
        errors.push('--tag requires a value like v1.2.3');
      } else {
        options.tag = value;
        i += 1;
      }
    } else if (arg.startsWith('--tag=')) {
      options.tag = arg.slice('--tag='.length);
    } else {
      errors.push(`unknown argument: ${arg}`);
    }
  }
  return { options, errors };
}

function main() {
  const { options, errors } = parseArgs(process.argv.slice(2));
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
  if (errors.length > 0) {
    for (const error of errors) console.error(error);
    process.exit(2);
  }
  const result = checkVersion(root, options);
  if (!result.ok) {
    for (const error of result.errors) console.error(`version check: ${error}`);
    process.exit(1);
  }
  const tagNote = options.tag ? ` and tag ${options.tag}` : '';
  console.log(`version ${result.version} matches${tagNote}`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
