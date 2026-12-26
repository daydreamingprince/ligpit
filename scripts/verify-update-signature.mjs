#!/usr/bin/env node
// Checks one release update file and its .sig against the public key and
// version in the app config. Used by the release builds before uploading
// anything. Prints no key material.

import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';
import { readUpdateConfigKey } from './check-update-key.mjs';
import { verifySignature } from './minisign.mjs';

export function verifyUpdateFile(configPath, filePath) {
  const pubkey = readUpdateConfigKey(configPath);
  const config = JSON.parse(readFileSync(configPath, 'utf8'));
  const version = config?.version;
  if (typeof version !== 'string' || version.trim() === '') {
    throw new Error(`${configPath} has no version`);
  }
  const file = resolve(filePath);
  if (!existsSync(file)) throw new Error(`update file is missing: ${file}`);
  const sigPath = `${file}.sig`;
  if (!existsSync(sigPath)) throw new Error(`update signature is missing: ${sigPath}`);
  const signature = readFileSync(sigPath, 'utf8').trim();
  return verifySignature({
    pubkey,
    signature,
    filePath: file,
    filename: file.split(/[\\/]/).at(-1),
    version,
    source: `${file.split(/[\\/]/).at(-1)}.sig`,
  });
}

function parseArgs(argv) {
  const options = { config: null, file: null };
  const errors = [];
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--config') {
      i += 1;
      if (i >= argv.length) errors.push('--config requires a value');
      else options.config = argv[i];
    } else if (arg === '--file') {
      i += 1;
      if (i >= argv.length) errors.push('--file requires a value');
      else options.file = argv[i];
    } else if (!arg.startsWith('-') && options.file === null) {
      options.file = arg;
    } else {
      errors.push(`unknown argument: ${arg}`);
    }
  }
  if (options.config === null) errors.push('--config <tauri.conf.json> is required');
  if (options.file === null) errors.push('--file <update file> is required');
  return { options, errors };
}

function main() {
  const { options, errors } = parseArgs(process.argv.slice(2));
  if (errors.length > 0) {
    for (const error of errors) console.error(`verify-update-signature: ${error}`);
    console.error('usage: node scripts/verify-update-signature.mjs --config src-tauri/tauri.conf.json --file <update file>');
    process.exit(2);
  }
  try {
    const checked = verifyUpdateFile(resolve(options.config), options.file);
    console.log(`update signature matches ${checked.file} for version ${checked.version}`);
  } catch (error) {
    console.error(`Release stopped: update signature check failed: ${error.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
