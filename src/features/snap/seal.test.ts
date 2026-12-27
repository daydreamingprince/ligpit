import '../../../src-tauri/src/snap/page/seal.js';

const { seal, open, hkdf, hmac, sha256, join } = (globalThis as any).ligpitSeal;
const unhex = (s: string) => Uint8Array.from(s.match(/../g) ?? [], (b) => parseInt(b, 16));
const hex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
const text = (s: string) => new TextEncoder().encode(s);
const range = (from: number, n: number) => Uint8Array.from({ length: n }, (_, i) => from + i);

// The worked example of docs/plans/phone-snap-protocol.md.
const secret = range(0, 32);
const ikm = join(range(32, 32), range(64, 32));
const id = range(96, 16);

describe('the sealing on the phone', () => {
  it('matches SHA-256 of known words, long and short', () => {
    expect(hex(sha256(text('abc')))).toBe('ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad');
    expect(hex(sha256(text('abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq')))).toBe('248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1');
  });

  it('makes the protocol example keys and proofs', () => {
    const info = text('ligpit-snap-v1 phone proof');
    const key = hkdf(secret, ikm, info);
    expect(hex(key)).toBe('77ee86a34cd6c0b5928126615fb15323ab105c6ee6e66f4cf3e906b0ad4d9def');
    expect(hex(hmac(key, info))).toBe('6b037d91dda3c115639f85640c6d8194fbb35038c530ae495fdf84804acc5cae');
  });

  it('seals the protocol example data piece, opens its reply and refuses a changed one', () => {
    const request = hkdf(secret, join(ikm, id), text('ligpit-snap-v1 upload request'));
    const answer = hkdf(secret, join(ikm, id), text('ligpit-snap-v1 upload reply'));
    const nonce = (i: number) => unhex(`${'00'.repeat(11)}${i.toString(16).padStart(2, '0')}`);
    const aad = (what: string, i: number, of: number) => join(text(`ligpit-snap-v1 ${what}`), id, unhex(i.toString(16).padStart(8, '0')), unhex(of.toString(16).padStart(8, '0')));
    expect(hex(seal(request, nonce(1), aad('piece', 1, 1), text('abc')))).toBe('47b8e87ae87833a9823497e74bbd700d1af08f');
    const reply = unhex('017a69ee14529ba6c1b7ea9a1de8d5501473a64ff5d1a7f3593197');
    expect(new TextDecoder().decode(open(answer, nonce(0), aad('reply', 0, 0), reply))).toBe('{"ok":true}');
    reply[0]! ^= 1;
    expect(open(answer, nonce(0), aad('reply', 0, 0), reply)).toBeNull();
  });

  it('matches the RFC 8439 sealing example, over more than one block', () => {
    const key = range(0x80, 32);
    const nonce = unhex('070000004041424344454647');
    const aad = unhex('50515253c0c1c2c3c4c5c6c7');
    const plain = text("Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.");
    const out = seal(key, nonce, aad, plain);
    expect(hex(out.subarray(0, 16))).toBe('d31a8d34648e60db7b86afbc53ef7ec2');
    expect(hex(out.subarray(-16))).toBe('1ae10b594f09e26a7e902ecbd0600691');
    expect(hex(open(key, nonce, aad, out))).toBe(hex(plain));
  });
});
