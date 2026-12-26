#!/usr/bin/env node
// Refuses a release build while the updater public key is still the placeholder
// or is not a readable minisign public key. Used only for tagged releases.

import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { parsePublicKey } from './minisign.mjs';
import { fileURLToPath } from 'node:url';
import process from 'node:process';

export const PLACEHOLDER = 'LIGPIT_UPDATE_PUBLIC_KEY_NOT_SET';

export function configuredPublicKey(root) {
  const config = JSON.parse(readFileSync(join(root, 'src-tauri', 'tauri.conf.json'), 'utf8'));
  const key = config?.plugins?.updater?.pubkey;
  return typeof key === 'string' ? key.trim() : '';
}

export function readUpdateConfigKey(configPath) {
  let config;
  try {
    config = JSON.parse(readFileSync(configPath, 'utf8'));
  } catch (error) {
    throw new Error(`cannot read update config ${configPath}: ${error.message}`);
  }
  const key = config?.plugins?.updater?.pubkey;
  const trimmed = typeof key === 'string' ? key.trim() : '';
  if (!trimmed || trimmed === PLACEHOLDER) {
    throw new Error(`plugins.updater.pubkey is still ${PLACEHOLDER}; set the real update public key before a release`);
  }
  try {
    parsePublicKey(trimmed, 'plugins.updater.pubkey');
  } catch (error) {
    throw new Error(`plugins.updater.pubkey is not a valid minisign public key: ${error.message}`);
  }
  return trimmed;
}

export function checkUpdateKey(root) {
  let key;
  try {
    key = configuredPublicKey(root);
  } catch (error) {
    return { ok: false, reason: `cannot read src-tauri/tauri.conf.json: ${error.message}` };
  }
  if (!key) {
    return { ok: false, reason: 'plugins.updater.pubkey is empty; set the real update public key before a release' };
  }
  if (key === PLACEHOLDER) {
    return { ok: false, reason: `plugins.updater.pubkey is still ${PLACEHOLDER}; set the real update public key before a release` };
  }
  try {
    parsePublicKey(key, 'plugins.updater.pubkey');
  } catch (error) {
    return { ok: false, reason: `plugins.updater.pubkey is not a valid minisign public key: ${error.message}` };
  }
  return { ok: true, reason: '' };
}

function main() {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
  const result = checkUpdateKey(root);
  if (!result.ok) {
    console.error(`Release stopped: ${result.reason}.`);
    process.exit(1);
  }
  console.log('update public key is set');
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
