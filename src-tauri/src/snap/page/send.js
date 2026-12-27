'use strict';
// How a photo gets from the phone to the computer: docs/plans/phone-snap-protocol.md.
// The server puts this after seal.js and before phone.js.
(() => {
  const PIECE = 256 * 1024;
  const WAIT = 20000;
  const DONE_WAIT = 120000;
  // A phone's canvas gives up somewhere past this many pixels.
  const CANVAS_PIXELS = 16000000;
  const { join, hmac, hkdf, seal, open, same } = globalThis.ligpitSeal;

  const text = (s) => new TextEncoder().encode(s);
  const hex = (bytes) => Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
  const unhex = (s) => Uint8Array.from(String(s).match(/../g) || [], (pair) => parseInt(pair, 16));
  const random = (n) => crypto.getRandomValues(new Uint8Array(n));
  const number = (n) => {
    const out = new Uint8Array(4);
    new DataView(out.buffer).setUint32(0, n);
    return out;
  };
  const no = (reason) => Object.assign(new Error(reason), { reason });

  /** What the computer's refusal means to the person holding the phone. */
  const REASONS = {
    expired: 'expired', stopped: 'closed', too_many_attempts: 'expired', already_paired: 'taken',
    wrong_proof: 'expired', too_large: 'tooLarge', too_many_pixels: 'tooLarge',
    unsupported_type: 'notPicture', too_many_photos: 'full', session_full: 'full',
  };

  function ask(method, path, body, onSent, wait) {
    return new Promise((done, fail) => {
      const request = new XMLHttpRequest();
      request.open(method, path);
      request.timeout = wait || WAIT;
      if (onSent) request.upload.onprogress = (event) => event.lengthComputable && onSent(event.loaded / event.total);
      request.onload = () => {
        let reply = null;
        try {
          reply = JSON.parse(request.responseText);
        } catch {
          // Not the computer's words; treated as a failed send.
        }
        if (request.status === 200 && reply) done(reply);
        else fail(no((reply && REASONS[reply.error]) || 'failed'));
      };
      request.onerror = request.ontimeout = request.onabort = () => fail(no('failed'));
      request.send(body ? JSON.stringify(body) : null);
    });
  }

  const secretText = location.hash.slice(1);
  // Out of the address at once, so the phone's history and tab sync do not keep the key.
  if (secretText) history.replaceState(null, '', location.pathname);
  let pairing = null;
  let keptCode = null;

  function phoneCode(s) {
    const valid = (value) =>
      value && value.s === hex(s) && /^[0-9a-f]{64}$/i.test(String(value.c || ''));
    let kept = null;
    try {
      kept = JSON.parse(localStorage.getItem('ligpit-phone'));
    } catch {
      // Storage is switched off.
    }
    if (!valid(kept)) kept = valid(keptCode) ? keptCode : null;
    const c = kept ? unhex(kept.c) : random(32);
    keptCode = { s: hex(s), c: hex(c) };
    try {
      localStorage.setItem('ligpit-phone', JSON.stringify(keptCode));
    } catch {
      // Storage is switched off.
    }
    return c;
  }

  async function pair() {
    // A page loaded again has no key left.
    if (!/^[0-9a-f]{64}$/i.test(secretText)) throw no('rescan');
    const secret = unhex(secretText);
    const s = unhex((await ask('GET', '/api/hello')).s);
    // Kept with the computer's number for this code, so that scanning again is still the same
    // phone. Neither is the secret: both travel in the open.
    const c = phoneCode(s);
    const ikm = join(s, c);
    const proof = (who) => {
      const info = text(`ligpit-snap-v1 ${who} proof`);
      return hmac(hkdf(secret, ikm, info), info);
    };
    const reply = await ask('POST', '/api/hello', { c: hex(c), proof: hex(proof('phone')) });
    // A computer that cannot prove it knows the secret gets no photo.
    if (!same(unhex(reply.proof), proof('server'))) throw no('failed');
    return { secret, ikm };
  }

  const hello = () => {
    pairing = pairing || pair().catch((error) => {
      pairing = null;
      throw error;
    });
    return pairing;
  };

  function kindOf(bytes) {
    const at = (from, to) => String.fromCharCode(...bytes.subarray(from, to));
    if (bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) return 'image/jpeg';
    if (at(1, 4) === 'PNG' && bytes[0] === 0x89) return 'image/png';
    if (at(0, 4) === 'RIFF' && at(8, 12) === 'WEBP') return 'image/webp';
    if (at(4, 8) === 'ftyp' && ['heic', 'heix', 'hevc', 'hevx', 'mif1', 'msf1'].includes(at(8, 12))) return 'image/heic';
    return null;
  }

  async function asJpeg(file) {
    const bitmap = await createImageBitmap(file);
    const scale = Math.min(1, Math.sqrt(CANVAS_PIXELS / (bitmap.width * bitmap.height)));
    const canvas = document.createElement('canvas');
    canvas.width = Math.floor(bitmap.width * scale);
    canvas.height = Math.floor(bitmap.height * scale);
    canvas.getContext('2d').drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    bitmap.close();
    const blob = await new Promise((done) => canvas.toBlob(done, 'image/jpeg', 0.92));
    if (!blob) throw no('failed');
    return blob;
  }

  const bytesOf = (blob) =>
    new Promise((done, fail) => {
      const reader = new FileReader();
      reader.onload = () => done(new Uint8Array(reader.result));
      reader.onerror = () => fail(no('failed'));
      reader.readAsArrayBuffer(blob);
    });

  /**
   * The bytes to send. A HEIC photo is made a JPEG where the phone can read it, because not
   * every computer can; anything else that is not one of the four kinds is made a JPEG too.
   */
  async function prepare(file) {
    let bytes = await bytesOf(file);
    let type = kindOf(bytes);
    if (type !== 'image/heic' && type) return { bytes, type, name: file.name };
    try {
      bytes = await bytesOf(await asJpeg(file));
      return { bytes, type: 'image/jpeg', name: String(file.name).replace(/\.[^.]*$/, '') + '.jpg' };
    } catch {
      if (type) return { bytes, type, name: file.name };
      throw no('notPicture');
    }
  }

  // The computer refuses slashes and control characters, and names over 200 characters.
  const clean = (name) =>
    Array.from(String(name || '').replace(/[\\/\u0000-\u001f\u007f-\u009f]/g, ' ').trim()).slice(-200).join('') || 'photo';

  async function send(file, onProgress) {
    const { secret, ikm } = await hello();
    const photo = await prepare(file);
    const size = photo.bytes.length;
    if (size > 20 * 1024 * 1024) throw no('tooLarge');
    const pieces = Math.ceil(size / PIECE);
    const id = random(16);
    const all = join(ikm, id);
    const request = hkdf(secret, all, text('ligpit-snap-v1 upload request'));
    const answer = hkdf(secret, all, text('ligpit-snap-v1 upload reply'));
    const nonce = (index) => join(new Uint8Array(8), number(index));
    const aad = (what, index, of) => join(text(`ligpit-snap-v1 ${what}`), id, number(index), number(of));
    const read = (reply, index) => {
      const plain = open(answer, nonce(index), aad('reply', index, 0), unhex(reply.sealed));
      if (!plain) throw no('failed');
      return JSON.parse(new TextDecoder().decode(plain));
    };
    const put = async (index, plain, onSent) => {
      const data = hex(seal(request, nonce(index), aad('piece', index, index && pieces), plain));
      read(await ask('POST', '/api/piece', { upload: hex(id), index, data }, onSent), index);
    };

    await put(0, text(JSON.stringify({ name: clean(photo.name), type: photo.type, size, pieces })));
    for (let index = 1; index <= pieces; index += 1) {
      const from = (index - 1) * PIECE;
      const part = photo.bytes.subarray(from, from + PIECE);
      await put(index, part, (done) => onProgress((from + done * part.length) / size));
      onProgress((from + part.length) / size);
    }
    read(await ask('POST', '/api/done', { upload: hex(id) }, null, DONE_WAIT), 0xffffffff);
  }

  window.ligpitHello = () => hello().then(() => {});
  window.ligpitSend = send;
})();
