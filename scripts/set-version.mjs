#!/usr/bin/env node
// Changes the app version everywhere it is written: the package, lock,
// Cargo, tauri config, README, install guide, site pages, issue templates and
// the About screen test. It never edits CHANGELOG.md or historical records.

import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';
import { checkVersion, isValidSemver, PUBLIC_VERSION_PLACES } from './check-version.mjs';

function readJson(root, rel, files) {
  const raw = readFileSync(join(root, rel), 'utf8');
  files.set(rel, raw);
  return JSON.parse(raw);
}

function jsonText(value) {
  return `${JSON.stringify(value, null, 2)}\n`;
}

function replaceCargoPackageVersion(text, version) {
  const lines = text.split(/\r?\n/);
  let inPackage = false;
  let changed = false;
  for (let index = 0; index < lines.length; index += 1) {
    const trimmed = lines[index].trim();
    if (trimmed.startsWith('[')) {
      inPackage = trimmed === '[package]';
      continue;
    }
    if (!inPackage) continue;
    if (/^version\s*=\s*(?:"[^"]*"|'[^']*')/.test(trimmed)) {
      lines[index] = `version = "${version}"`;
      changed = true;
      break;
    }
  }
  if (!changed) throw new Error('src-tauri/Cargo.toml [package] has no version line');
  return lines.join('\n');
}

function replaceCargoLockVersion(text, version) {
  const marker = /(^|\n)\[\[package\]\]\r?\n/;
  const matches = [...text.matchAll(new RegExp(marker.source, 'gm'))];
  if (matches.length === 0) throw new Error('src-tauri/Cargo.lock has no package blocks');
  for (let i = matches.length - 1; i >= 0; i -= 1) {
    const start = matches[i].index + matches[i][1].length;
    const end = i + 1 < matches.length ? matches[i + 1].index : text.length;
    const block = text.slice(start, end);
    if (!/^name\s*=\s*"ligpit"/m.test(block)) continue;
    const next = block.replace(/^version\s*=\s*"[^"]*"/m, `version = "${version}"`);
    if (next === block) throw new Error('src-tauri/Cargo.lock ligpit has no version line');
    return text.slice(0, start) + next + text.slice(end);
  }
  throw new Error('src-tauri/Cargo.lock has no ligpit package version');
}
export function setVersion(root, newVersion) {
  const base = resolve(root);
  if (!isValidSemver(newVersion)) {
    throw new Error(`"${newVersion}" is not a valid semantic version`);
  }
  const before = checkVersion(base);
  if (!before.ok) {
    throw new Error(`version files are not ready: ${before.errors.join('; ')}`);
  }
  const from = before.version;
  if (from === newVersion) {
    throw new Error(`already at version ${newVersion}`);
  }
  const files = new Map();
  try {
    const packageJson = readJson(base, 'package.json', files);
    packageJson.version = newVersion;
    files.set('package.json', jsonText(packageJson));

    const packageLock = readJson(base, 'package-lock.json', files);
    packageLock.version = newVersion;
    if (!packageLock.packages || typeof packageLock.packages[''] !== 'object') {
      throw new Error('package-lock.json has no packages[""] entry');
    }
    packageLock.packages[''].version = newVersion;
    files.set('package-lock.json', jsonText(packageLock));

    // Only the version changes here: writing the JSON again would reflow the file.
    const tauriConfig = readFileSync(join(base, 'src-tauri/tauri.conf.json'), 'utf8');
    files.set(
      'src-tauri/tauri.conf.json',
      tauriConfig.replace(`"version": "${from}"`, () => `"version": "${newVersion}"`),
    );

    const cargoToml = readFileSync(join(base, 'src-tauri/Cargo.toml'), 'utf8');
    files.set('src-tauri/Cargo.toml', replaceCargoPackageVersion(cargoToml, newVersion));
    const cargoLock = readFileSync(join(base, 'src-tauri/Cargo.lock'), 'utf8');
    files.set('src-tauri/Cargo.lock', replaceCargoLockVersion(cargoLock, newVersion));

    for (const place of PUBLIC_VERSION_PLACES) {
      const raw = readFileSync(join(base, place.path), 'utf8');
      const escapedFrom = from.replace(/\./g, '\\.');
      const escapedTo = newVersion.replace(/\./g, '\\.');
      if (!raw.includes(from) && !raw.includes(escapedFrom)) {
        throw new Error(`${place.path} does not contain version ${from}`);
      }
      const replaced = raw
        .split(from).join(newVersion)
        .split(escapedFrom).join(escapedTo);
      files.set(place.path, replaced);
    }
  } catch (error) {
    throw new Error(`could not change version: ${error.message}`);
  }
  const originals = new Map();
  for (const rel of files.keys()) {
    originals.set(rel, readFileSync(join(base, rel), 'utf8'));
  }
  try {
    for (const [rel, text] of files) {
      writeFileSync(join(base, rel), text);
    }
    const after = checkVersion(base);
    if (!after.ok) throw new Error(after.errors.join('; '));
  } catch (error) {
    // Put every file back if a check fails or a write is refused.
    for (const [rel, text] of originals) {
      try {
        writeFileSync(join(base, rel), text);
      } catch {
        // Best effort; the original error below is the useful one.
      }
    }
    throw new Error(`version change failed: ${error.message}`);
  }
  return { from, to: newVersion, files: [...files.keys()].sort() };
}

function parseArgs(argv) {
  const options = {
    root: resolve(dirname(fileURLToPath(import.meta.url)), '..'),
    version: null,
  };
  const errors = [];
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--root') {
      i += 1;
      if (i >= argv.length) errors.push('--root requires a value');
      else options.root = resolve(argv[i]);
    } else if (argv[i].startsWith('-')) {
      errors.push(`unknown argument: ${argv[i]}`);
    } else if (options.version === null) {
      options.version = argv[i];
    } else {
      errors.push(`unexpected argument: ${argv[i]}`);
    }
  }
  if (options.version === null) errors.push('a version like 0.2.0 is required');
  return { options, errors };
}

function main() {
  const { options, errors } = parseArgs(process.argv.slice(2));
  if (errors.length > 0) {
    for (const error of errors) console.error(`set-version: ${error}`);
    console.error('usage: node scripts/set-version.mjs [--root folder] <version>');
    process.exit(2);
  }
  try {
    const result = setVersion(options.root, options.version);
    console.log(`version changed from ${result.from} to ${result.to} in ${result.files.length} files`);
  } catch (error) {
    console.error(`set-version: ${error.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
