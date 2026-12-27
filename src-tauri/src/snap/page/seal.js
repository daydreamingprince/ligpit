'use strict';
// The sealing of docs/plans/phone-snap-protocol.md, for the phone. A page served over plain
// http gets no crypto.subtle, so SHA-256, HKDF, ChaCha20 and Poly1305 (RFC 8439) are written
// out here. seal.test.ts checks them against the protocol's worked example.
(() => {
  const K = [];
  const H = [];
  for (let n = 2; K.length < 64; n += 1) {
    let prime = true;
    for (let d = 2; d * d <= n; d += 1) if (n % d === 0) prime = false;
    if (!prime) continue;
    const bits = (root) => ((root % 1) * 2 ** 32) >>> 0;
    if (H.length < 8) H.push(bits(Math.sqrt(n)));
    K.push(bits(Math.cbrt(n)));
  }

  const join = (...parts) => {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const part of parts) {
      out.set(part, at);
      at += part.length;
    }
    return out;
  };

  function sha256(data) {
    const all = new Uint8Array((((data.length + 8) >> 6) + 1) << 6);
    all.set(data);
    all[data.length] = 0x80;
    const view = new DataView(all.buffer);
    view.setUint32(all.length - 8, Math.floor(data.length / 2 ** 29));
    view.setUint32(all.length - 4, (data.length * 8) >>> 0);
    const h = H.slice();
    const w = new Uint32Array(64);
    const turn = (x, n) => (x >>> n) | (x << (32 - n));
    for (let start = 0; start < all.length; start += 64) {
      for (let i = 0; i < 16; i += 1) w[i] = view.getUint32(start + i * 4);
      for (let i = 16; i < 64; i += 1) {
        const a = w[i - 15];
        const b = w[i - 2];
        w[i] = w[i - 16] + (turn(a, 7) ^ turn(a, 18) ^ (a >>> 3)) + w[i - 7] + (turn(b, 17) ^ turn(b, 19) ^ (b >>> 10));
      }
      let [a, b, c, d, e, f, g, last] = h;
      for (let i = 0; i < 64; i += 1) {
        const one = (last + (turn(e, 6) ^ turn(e, 11) ^ turn(e, 25)) + ((e & f) ^ (~e & g)) + K[i] + w[i]) >>> 0;
        const two = ((turn(a, 2) ^ turn(a, 13) ^ turn(a, 22)) + ((a & b) ^ (a & c) ^ (b & c))) >>> 0;
        [last, g, f, e, d, c, b, a] = [g, f, e, (d + one) >>> 0, c, b, a, (one + two) >>> 0];
      }
      [a, b, c, d, e, f, g, last].forEach((x, i) => (h[i] = (h[i] + x) >>> 0));
    }
    const out = new Uint8Array(32);
    h.forEach((x, i) => new DataView(out.buffer).setUint32(i * 4, x));
    return out;
  }

  function hmac(key, message) {
    const block = new Uint8Array(64);
    block.set(key.length > 64 ? sha256(key) : key);
    const inner = sha256(join(block.map((b) => b ^ 0x36), message));
    return sha256(join(block.map((b) => b ^ 0x5c), inner));
  }

  /** HKDF-SHA256, 32 bytes. */
  const hkdf = (salt, ikm, info) => hmac(hmac(salt, ikm), join(info, Uint8Array.of(1)));

  function chacha(key, counter, nonce, data) {
    const start = new Uint32Array(16);
    start.set([0x61707865, 0x3320646e, 0x79622d32, 0x6b206574]);
    const k = new DataView(key.buffer, key.byteOffset, 32);
    const n = new DataView(nonce.buffer, nonce.byteOffset, 12);
    for (let i = 0; i < 8; i += 1) start[4 + i] = k.getUint32(i * 4, true);
    for (let i = 0; i < 3; i += 1) start[13 + i] = n.getUint32(i * 4, true);
    const x = new Uint32Array(16);
    const stream = new Uint8Array(64);
    const words = new DataView(stream.buffer);
    const quarter = (a, b, c, d) => {
      for (const [p, q, r, bits] of [[a, b, d, 16], [c, d, b, 12], [a, b, d, 8], [c, d, b, 7]]) {
        x[p] += x[q];
        const v = x[r] ^ x[p];
        x[r] = (v << bits) | (v >>> (32 - bits));
      }
    };
    const out = new Uint8Array(data.length);
    for (let at = 0; at < data.length; at += 64) {
      start[12] = counter + at / 64;
      x.set(start);
      for (let round = 0; round < 10; round += 1) {
        quarter(0, 4, 8, 12);
        quarter(1, 5, 9, 13);
        quarter(2, 6, 10, 14);
        quarter(3, 7, 11, 15);
        quarter(0, 5, 10, 15);
        quarter(1, 6, 11, 12);
        quarter(2, 7, 8, 13);
        quarter(3, 4, 9, 14);
      }
      for (let i = 0; i < 16; i += 1) words.setUint32(i * 4, (x[i] + start[i]) >>> 0, true);
      const end = Math.min(64, data.length - at);
      for (let i = 0; i < end; i += 1) out[at + i] = data[at + i] ^ stream[i];
    }
    return out;
  }

  const little = (bytes) => {
    let n = 0n;
    for (let i = bytes.length - 1; i >= 0; i -= 1) n = (n << 8n) | BigInt(bytes[i]);
    return n;
  };

  function poly(key, message) {
    const r = little(key.subarray(0, 16)) & 0x0ffffffc0ffffffc0ffffffc0fffffffn;
    const p = (1n << 130n) - 5n;
    let sum = 0n;
    for (let at = 0; at < message.length; at += 16) {
      const part = message.subarray(at, at + 16);
      sum = ((sum + little(part) + (1n << BigInt(part.length * 8))) * r) % p;
    }
    sum += little(key.subarray(16, 32));
    return Uint8Array.from({ length: 16 }, (_, i) => Number((sum >> BigInt(i * 8)) & 0xffn));
  }

  function tag(key, nonce, aad, sealed) {
    const pad = (part) => new Uint8Array((16 - (part.length % 16)) % 16);
    const lengths = new Uint8Array(16);
    const view = new DataView(lengths.buffer);
    view.setUint32(0, aad.length, true);
    view.setUint32(8, sealed.length, true);
    const once = chacha(key, 0, nonce, new Uint8Array(32));
    return poly(once, join(aad, pad(aad), sealed, pad(sealed), lengths));
  }

  /** ChaCha20-Poly1305: the sealed bytes followed by the 16 byte tag. */
  function seal(key, nonce, aad, plain) {
    const sealed = chacha(key, 1, nonce, plain);
    return join(sealed, tag(key, nonce, aad, sealed));
  }

  /** The plain bytes, or null when the tag does not match. */
  function open(key, nonce, aad, bytes) {
    if (bytes.length < 16) return null;
    const sealed = bytes.subarray(0, bytes.length - 16);
    const given = bytes.subarray(bytes.length - 16);
    const made = tag(key, nonce, aad, sealed);
    return same(given, made) ? chacha(key, 1, nonce, sealed) : null;
  }

  /** Compares without stopping at the first difference. */
  const same = (a, b) => a.length === b.length && a.reduce((diff, x, i) => diff | (x ^ b[i]), 0) === 0;

  globalThis.ligpitSeal = { join, sha256, hmac, hkdf, seal, open, same };
})();
