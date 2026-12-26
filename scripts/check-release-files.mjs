#!/usr/bin/env node
// Checks the exact set of files in a release folder for one version, so a
// missing, renamed or unexpected file stops the release before publishing.

import { readdirSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';
import { isValidSemver } from './check-version.mjs';

export function expectedReleaseFiles(version, stage = 'final') {
  if (!isValidSemver(version)) throw new Error(`"${version}" is not a valid version`);
  const files = [
    `Ligpit_${version}_aarch64.app.tar.gz`,
    `Ligpit_${version}_aarch64.app.tar.gz.sig`,
    `Ligpit_${version}_aarch64.dmg`,
    `Ligpit_${version}_x64-setup.exe`,
    `Ligpit_${version}_x64-setup.exe.sig`,
  ];
  if (stage === 'final') files.push('latest.json', 'SHA256SUMS.txt');
  else if (stage !== 'pre') throw new Error(`unknown release stage ${stage}`);
  return files.sort();
}

export function checkReleaseFiles(dir, version, stage = 'final') {
  const expected = expectedReleaseFiles(version, stage);
  const root = resolve(dir);
  let entries;
  try {
    entries = readdirSync(root, { withFileTypes: true });
  } catch (error) {
    return { ok: false, files: [], errors: [`cannot read release folder ${root}: ${error.message}`] };
  }
  const errors = [];
  const files = [];
  for (const entry of entries) {
    if (!entry.isFile()) {
      errors.push(`${entry.name}: not a regular file`);
      continue;
    }
    files.push(entry.name);
  }
  files.sort();
  for (const name of expected) {
    if (!files.includes(name)) errors.push(`missing ${name}`);
  }
  for (const name of files) {
    if (!expected.includes(name)) errors.push(`unexpected file ${name}`);
  }
  return { ok: errors.length === 0, files, errors };
}

function parseArgs(argv) {
  const options = { dir: null, tag: null, version: null, stage: 'final' };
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
    if (arg === '--dir') options.dir = next();
    else if (arg === '--tag') options.tag = next();
    else if (arg === '--version') options.version = next();
    else if (arg === '--stage') options.stage = next();
    else if (options.dir === null) options.dir = arg;
    else errors.push(`unknown argument: ${arg}`);
  }
  if (options.dir === null) errors.push('--dir <folder> is required');
  const version = options.version ?? (options.tag ? options.tag.replace(/^v/, '') : null);
  if (version === null) errors.push('--tag vX.Y.Z or --version X.Y.Z is required');
  if (options.tag !== null && !/^v/.test(options.tag)) errors.push('tag must start with v');
  if (!['pre', 'final'].includes(options.stage)) errors.push('--stage must be pre or final');
  return { options: { ...options, version }, errors };
}

function main() {
  const { options, errors } = parseArgs(process.argv.slice(2));
  if (errors.length > 0) {
    for (const error of errors) console.error(`check-release-files: ${error}`);
    console.error('usage: node scripts/check-release-files.mjs --dir <folder> --tag vX.Y.Z [--stage pre|final]');
    process.exit(2);
  }
  try {
    if (options.tag !== null && options.version !== options.tag.replace(/^v/, '')) {
      throw new Error('tag and version disagree');
    }
    const result = checkReleaseFiles(options.dir, options.version, options.stage);
    if (!result.ok) {
      for (const error of result.errors) console.error(`Release stopped: ${error}`);
      process.exit(1);
    }
    console.log(`release files match for ${options.version} (${result.files.length} files)`);
  } catch (error) {
    console.error(`Release stopped: ${error.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
