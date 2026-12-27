// The phone's sender against a pretend computer that follows the protocol.
import '../../../src-tauri/src/snap/page/seal.js';

const { seal, open, hkdf, hmac, join } = (globalThis as any).ligpitSeal;
const unhex = (s: string) => Uint8Array.from(s.match(/../g) ?? [], (b) => parseInt(b, 16));
const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
const text = (s: string) => new TextEncoder().encode(s);
const be = (n: number) => unhex((n >>> 0).toString(16).padStart(8, '0'));

const secret = Uint8Array.from({ length: 32 }, (_, i) => i);
const serverRandom = Uint8Array.from({ length: 32 }, (_, i) => 32 + i);

const computer = {
  refuse: null as null | { path: string; status: number; error: string },
  lie: false,
  loseHello: false,
  c: new Uint8Array(),
  pairedC: null as null | Uint8Array,
  meta: null as null | { name: string; type: string; size: number; pieces: number },
  got: [] as number[],
};

const requests: { method: string; path: string; timeout: number }[] = [];

function answer(path: string, method: string, body: any): [number, object] {
  if (computer.refuse?.path === path) return [computer.refuse.status, { error: computer.refuse.error }];
  if (path === '/api/hello' && method === 'GET') return [200, { s: hex(serverRandom) }];
  if (path === '/api/hello') {
    const c = unhex(body.c);
    if (computer.pairedC && hex(computer.pairedC) !== hex(c)) return [409, { error: 'already_paired' }];
    const proof = (who: string) => {
      const info = text(`ligpit-snap-v1 ${who} proof`);
      return hex(hmac(hkdf(secret, join(serverRandom, c), info), info));
    };
    if (body.proof !== proof('phone')) return [403, { error: 'wrong_proof' }];
    computer.c = c;
    computer.pairedC = c;
    if (computer.loseHello) {
      computer.loseHello = false;
      return [500, { error: 'lost' }];
    }
    return [200, { proof: computer.lie ? '00'.repeat(32) : proof('server') }];
  }
  const ikm = join(serverRandom, computer.c);
  const id = unhex(body.upload);
  const all = join(ikm, id);
  const request = hkdf(secret, all, text('ligpit-snap-v1 upload request'));
  const reply = hkdf(secret, all, text('ligpit-snap-v1 upload reply'));
  const nonce = (i: number) => join(new Uint8Array(8), be(i));
  const aad = (what: string, i: number, of: number) => join(text(`ligpit-snap-v1 ${what}`), id, be(i), be(of));
  const sealed = (i: number) => ({ sealed: hex(seal(reply, nonce(i), aad('reply', i, 0), text('{"ok":true}'))) });
  if (path === '/api/done') return [200, sealed(0xffffffff)];
  const plain = open(request, nonce(body.index), aad('piece', body.index, body.index && computer.meta!.pieces), unhex(body.data));
  if (!plain) return [400, { error: 'bad_request' }];
  if (body.index === 0) computer.meta = JSON.parse(new TextDecoder().decode(plain));
  else computer.got = computer.got.concat(Array.from(plain));
  return [200, sealed(body.index)];
}

class PretendRequest {
  upload: { onprogress?: (e: object) => void } = {};
  status = 0;
  responseText = '';
  timeout = 0;
  onload?: () => void;
  onerror?: () => void;
  method = '';
  path = '';
  open(method: string, path: string) {
    this.method = method;
    this.path = path;
  }
  send(body: string | null) {
    requests.push({ method: this.method, path: this.path, timeout: this.timeout });
    queueMicrotask(() => {
      const [status, reply] = answer(this.path, this.method, body && JSON.parse(body));
      this.status = status;
      this.responseText = JSON.stringify(reply);
      this.upload.onprogress?.({ lengthComputable: true, loaded: 1, total: 1 });
      this.onload?.();
    });
  }
}

const photo = (bytes: number[], length: number, name = 'receipt.jpg') => {
  const data = new Uint8Array(length).fill(7);
  data.set(bytes);
  return new File([data], name, { type: 'image/jpeg' });
};
const JPEG = [0xff, 0xd8, 0xff];

async function load() {
  vi.resetModules();
  // @ts-expect-error a plain script for the phone, with no types
  await import('../../../src-tauri/src/snap/page/send.js');
  return window as unknown as { ligpitHello: () => Promise<void>; ligpitSend: (file: File, onProgress: (n: number) => void) => Promise<void> };
}

beforeEach(() => {
  vi.stubGlobal('XMLHttpRequest', PretendRequest);
  window.location.hash = hex(secret);
  localStorage.clear();
  window.location.hash = hex(secret);
  Object.assign(computer, {
    refuse: null, lie: false, loseHello: false, c: new Uint8Array(), pairedC: null, meta: null, got: [],
  });
  requests.length = 0;
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('the phone’s sender', () => {
  it('pairs, sends a photo in pieces and reports what was really sent', async () => {
    const phone = await load();
    const parts: number[] = [];
    await phone.ligpitSend(photo(JPEG, 600_000, 'a/b\\receipt.jpg'), (n) => parts.push(n));
    expect(computer.meta).toEqual({ name: 'a b receipt.jpg', type: 'image/jpeg', size: 600_000, pieces: 3 });
    expect(computer.got).toHaveLength(600_000);
    expect(parts.at(-1)).toBe(1);
    expect(parts).toEqual([...parts].sort((a, b) => a - b));
  });

  it('takes the code out of the address, and is the same phone when it scans again', async () => {
    await (await load()).ligpitHello();
    expect(window.location.hash).toBe('');
    const first = hex(computer.c);
    window.location.hash = hex(secret);
    await (await load()).ligpitHello();
    expect(hex(computer.c)).toBe(first);
  });

  it('gives the finished upload a much longer wait than the other calls', async () => {
    const phone = await load();
    await phone.ligpitSend(photo(JPEG, 10), () => {});
    const done = requests.filter((request) => request.path === '/api/done');
    expect(done).toHaveLength(1);
    expect(done[0].timeout).toBeGreaterThanOrEqual(120_000);
    for (const request of requests.filter((item) => item.path !== '/api/done')) {
      expect(request.timeout).toBe(20_000);
    }
  });

  it('keeps the same phone number when the hello reply is lost and storage is blocked', async () => {
    const get = vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('storage blocked');
    });
    const set = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('storage blocked');
    });
    computer.loseHello = true;
    const phone = await load();
    await expect(phone.ligpitHello()).rejects.toMatchObject({ reason: 'failed' });
    const first = hex(computer.pairedC!);
    await phone.ligpitHello();
    expect(hex(computer.pairedC!)).toBe(first);
    get.mockRestore();
    set.mockRestore();
  });

  it.each([
    ['/api/hello', 410, 'expired', 'expired'],
    ['/api/hello', 409, 'already_paired', 'taken'],
    ['/api/piece', 413, 'too_large', 'tooLarge'],
    ['/api/done', 415, 'unsupported_type', 'notPicture'],
    ['/api/done', 429, 'session_full', 'full'],
    ['/api/done', 400, 'bad_request', 'failed'],
  ])('says what a refusal at %s (%i %s) means', async (path, status, error, reason) => {
    computer.refuse = { path, status, error };
    const phone = await load();
    await expect(phone.ligpitSend(photo(JPEG, 10), () => {})).rejects.toMatchObject({ reason });
  });

  it('sends nothing to a computer that cannot prove it knows the secret', async () => {
    computer.lie = true;
    const phone = await load();
    await expect(phone.ligpitSend(photo(JPEG, 10), () => {})).rejects.toMatchObject({ reason: 'failed' });
    expect(computer.meta).toBeNull();
  });

  it('asks nothing of the computer when the address carries no code', async () => {
    window.location.hash = '';
    const phone = await load();
    await expect(phone.ligpitHello()).rejects.toMatchObject({ reason: 'rescan' });
  });

  it('refuses a file that is no picture and that the phone cannot draw', async () => {
    const phone = await load();
    await expect(phone.ligpitSend(photo([1, 2, 3], 10), () => {})).rejects.toMatchObject({ reason: 'notPicture' });
  });

  it('makes a HEIC photo a JPEG where the phone can read it, and sends it as it is where not', async () => {
    const heic = [0, 0, 0, 24, ...text('ftypheic')];
    const phone = await load();
    await phone.ligpitSend(photo(heic, 40, 'IMG.HEIC'), () => {});
    expect(computer.meta).toMatchObject({ type: 'image/heic', name: 'IMG.HEIC' });

    vi.stubGlobal('createImageBitmap', async () => ({ width: 8000, height: 6000, close() {} }));
    const sizes: number[] = [];
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({ drawImage() {} } as never);
    vi.spyOn(HTMLCanvasElement.prototype, 'toBlob').mockImplementation(function (this: HTMLCanvasElement, done) {
      sizes.push(this.width * this.height);
      done(new Blob([new Uint8Array(JPEG)]));
    });
    await phone.ligpitSend(photo(heic, 40, 'IMG.HEIC'), () => {});
    expect(computer.meta).toMatchObject({ type: 'image/jpeg', name: 'IMG.jpg', size: 3 });
    expect(sizes[0]).toBeLessThanOrEqual(16_000_000);
    vi.restoreAllMocks();
  });
});
