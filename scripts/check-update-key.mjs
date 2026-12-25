#!/usr/bin/env node
// Refuses a release build while the updater public key is still the placeholder
// or is not a readable minisign public key. Used only for tagged releases.

import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';

export const PLACEHOLDER = 'LIGPIT_UPDATE_PUBLIC_KEY_NOT_SET';

export function configuredPublicKey(root) {
  const config = JSON.parse(readFileSync(join(root, 'src-tauri', 'tauri.conf.json'), 'utf8'));
  const key = config?.plugins?.updater?.pubkey;
  return typeof key === 'string' ? key.trim() : '';
}

export function checkUpdateKey(root) {
  const key = configuredPublicKey(root);
  if (!key || key === PLACEHOLDER) {
    return { ok: false, reason: `plugins.updater.pubkey is still ${PLACEHOLDER || '(empty)'}; set the real update public key before a release` };
  }
  let decoded;
  try {
    decoded = Buffer.from(key, 'base64').toString('utf8');
  } catch {
    return { ok: false, reason: 'plugins.updater.pubkey is not valid base64' };
  }
  if (!decoded.startsWith('untrusted comment: minisign public key:')) {
    return { ok: false, reason: 'plugins.updater.pubkey is not a minisign public key' };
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
