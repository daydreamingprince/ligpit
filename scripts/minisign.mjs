// Reads and checks Tauri/minisign public keys, signatures and the files they
// sign. Uses only Node's built-in crypto; no network and no new dependency.

import { createHash, createPublicKey, verify } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { basename } from 'node:path';

export class MinisignError extends Error {
  constructor(message) {
    super(message);
    this.name = 'MinisignError';
  }
}

function strictBase64(value, what) {
  const text = String(value ?? '').trim();
  if (text === '' || text.length % 4 !== 0 || !/^[A-Za-z0-9+/]+={0,2}$/.test(text)) {
    throw new MinisignError(`${what} is not valid base64`);
  }
  return Buffer.from(text, 'base64');
}

export function parsePublicKey(value, source = 'public key') {
  const raw = String(value ?? '').trim();
  if (raw === '') throw new MinisignError(`${source} is empty`);
  let text = raw;
  if (!raw.startsWith('untrusted comment:')) {
    text = strictBase64(raw, source).toString('utf8');
  }
  const lines = text.split(/\r?\n/).map((line) => line.trim()).filter((line) => line !== '');
  if (lines.length !== 2) {
    throw new MinisignError(`${source} must have a comment line and one key line`);
  }
  if (!lines[0].startsWith('untrusted comment: minisign public key:')) {
    throw new MinisignError(`${source} is not a minisign public key`);
  }
  const bytes = strictBase64(lines[1], source);
  if (bytes.length !== 42) {
    throw new MinisignError(`${source} key line must be 42 bytes, found ${bytes.length}`);
  }
  const algorithm = bytes.subarray(0, 2).toString('ascii');
  if (algorithm !== 'Ed' && algorithm !== 'ED') {
    throw new MinisignError(`${source} uses an unsupported minisign algorithm`);
  }
  const key = bytes.subarray(10);
  if (key.every((byte) => byte === 0)) {
    throw new MinisignError(`${source} has an empty key`);
  }
  return {
    raw: strictBase64(raw),
    algorithm,
    keyId: bytes.subarray(2, 10),
    key,
  };
}

export function parseSignature(value, source = 'signature', options = {}) {
  const strict = options.strict === true;
  const raw = String(value ?? '').trim();
  if (raw === '') throw new MinisignError(`${source} is empty`);
  const text = strictBase64(raw, source).toString('utf8').replace(/\r?\n$/, '');
  const lines = text.split(/\r?\n/);
  if (lines.length < 4) throw new MinisignError(`${source} is not a minisign signature`);
  if (strict && lines.length !== 4) throw new MinisignError(`${source} has extra lines`);
  if (!lines[0].startsWith('untrusted comment: signature')) {
    throw new MinisignError(`${source} is not a minisign signature`);
  }
  const main = strictBase64(lines[1], `${source} signature line`);
  const algorithm = main.subarray(0, 2).toString('ascii');
  if (strict && main.length !== 74) {
    throw new MinisignError(`${source} signature line must be 74 bytes, found ${main.length}`);
  }
  if (strict && algorithm !== 'Ed' && algorithm !== 'ED') {
    throw new MinisignError(`${source} uses an unsupported minisign algorithm`);
  }
  if (!lines[2].startsWith('trusted comment: ')) {
    throw new MinisignError(`${source} has no trusted comment`);
  }
  const trustedLine = lines[2];
  const trustedComment = trustedLine.slice('trusted comment: '.length);
  const global = strictBase64(lines[3], `${source} trusted signature`);
  if (strict && global.length !== 64) {
    throw new MinisignError(`${source} trusted signature must be 64 bytes`);
  }
  const fields = {};
  for (const field of trustedComment.split('\t')) {
    const at = field.indexOf(':');
    if (at <= 0) continue;
    const name = field.slice(0, at);
    const val = field.slice(at + 1).trim();
    if (name === 'file' || name === 'version') {
      if (Object.hasOwn(fields, name)) {
        throw new MinisignError(`${source} has more than one ${name} field`);
      }
      fields[name] = val;
    }
  }
  if (!fields.version) {
    throw new MinisignError(`${source} does not name an app version`);
  }
  return {
    algorithm,
    keyId: main.subarray(2, 10),
    signature: main.subarray(10),
    globalSignature: global,
    trustedLine,
    trustedComment,
    file: fields.file ?? null,
    version: fields.version.trim(),
  };
}

export function signatureVersion(signature) {
  return parseSignature(signature).version;
}

export function signatureFile(signature) {
  return parseSignature(signature).file;
}

function sameVersion(signed, expected) {
  return String(signed).trim().replace(/^v/, '') === String(expected).trim().replace(/^v/, '');
}

export function verifySignature({
  pubkey,
  signature,
  bytes = null,
  filePath = null,
  filename = null,
  version = null,
  source = 'signature',
}) {
  const key = parsePublicKey(pubkey, 'update public key');
  const sig = parseSignature(signature, source, { strict: true });
  if (!key.keyId.equals(sig.keyId)) {
    throw new MinisignError(`${source} was made with a different signing key`);
  }
  if (sig.file === null) {
    throw new MinisignError(`${source} does not name the file it signed`);
  }
  const wantedName = filename ?? (filePath ? basename(filePath) : null);
  if (wantedName !== null && sig.file !== wantedName) {
    throw new MinisignError(
      `${source} belongs to another file (${sig.file}), not ${wantedName}`,
    );
  }
  if (version !== null && !sameVersion(sig.version, version)) {
    throw new MinisignError(`${source} is for version ${sig.version}, not ${version}`);
  }
  const data = bytes ?? (filePath ? readFileSync(filePath) : null);
  if (data === null) throw new MinisignError(`no bytes to check for ${source}`);
  const toVerify = sig.algorithm === 'ED'
    ? createHash('blake2b512').update(data).digest()
    : data;
  const spki = Buffer.concat([
    Buffer.from('302a300506032b6570032100', 'hex'),
    key.key,
  ]);
  const publicKey = createPublicKey({ key: spki, format: 'der', type: 'spki' });
  if (!verify(null, toVerify, publicKey, sig.signature)) {
    throw new MinisignError(`${source} does not match the file bytes`);
  }
  const global = Buffer.concat([sig.signature, Buffer.from(sig.trustedComment, 'utf8')]);
  if (!verify(null, global, publicKey, sig.globalSignature)) {
    throw new MinisignError(`${source} trusted comment was changed`);
  }
  return {
    file: sig.file,
    version: sig.version,
    algorithm: sig.algorithm,
    keyId: key.keyId.toString('hex'),
  };
}
