# Phone Snap protocol, version 1

This is the agreed wire protocol between the Ligpit desktop app and the phone
page it serves over the home Wi-Fi. The desktop code is in
`src-tauri/src/snap/`; the worked example below is checked by a test in
`src-tauri/tests/snap.rs`.

## What it protects, and what it does not

A 256-bit one-time secret lives in the address after `#`:

```
http://<lan-ip>:<port>/#<64 lowercase hex characters>
```

Browsers never send the fragment to the server and it does not appear in the
request line, the Host header, logs or files. The phone and computer use it
only in memory. Every message is derived from it with HKDF-SHA256 and sealed
with ChaCha20-Poly1305 using `ring`; no cipher is written by hand.

It protects the photo and its details (name, type, size and piece count) from
someone on the same Wi-Fi who listens passively or changes the upload traffic:
fresh keys are made for each direction and purpose, the phone and computer
prove they know the secret without sending it, and each numbered piece is
bound to the upload id, the piece index and the piece count. Changed, repeated,
reordered, cut or padded uploads are refused.

It does **not** protect against someone who can change traffic on the network
and make the phone load a different page. The page itself arrives over plain
HTTP with no certificate; an active attacker could serve a changed page, take
the secret from it, or show false words. Nor does it hide which addresses and
times a phone visited the computer. The secret is single-use and expires after
ten minutes, so a stolen page cannot be replayed against a new session.

Why there is no six-digit code path: six digits carry only about 20 bits of
entropy. A five-try lockout per peer is only a small brake, not a guess barrier:
anyone who records one handshake or upload could try all one million codes offline against
the HKDF/HMAC output and recover the keys. A typed code cannot honestly carry
the same guarantee as the 256-bit QR secret. The code field in the old plan
should not be built. If a typed route is wanted later, it needs a password
authenticated key exchange (for example SPAKE2 or CPace) with its own limits,
or a QR-only flow; until then, the desktop should say to scan the QR or use
AirDrop, a USB cable or Nearby Share.

## Primitives

- `HKDF-SHA256(salt, ikm, info)` produces 32 bytes. `salt` is always the
  one-time secret; `ikm` and `info` are given below.
- `HMAC-SHA256(key, message)` produces 32 bytes.
- `ChaCha20-Poly1305(key, nonce, aad, plaintext)` produces ciphertext followed
  by a 16-byte tag. The nonce is 12 bytes.
- Random values: server `S` (32 bytes, made at session start), phone `C`
  (32 bytes per pairing), upload id (16 bytes per photo).
- Hex is lowercase in the protocol. Inputs accept either case.

Let `ikm = S || C` (64 bytes) and `upload_ikm = S || C || upload_id` (80 bytes).

```
phone_proof_key    = HKDF-SHA256(secret, ikm, "ligpit-snap-v1 phone proof")
server_proof_key   = HKDF-SHA256(secret, ikm, "ligpit-snap-v1 server proof")
upload_request_key = HKDF-SHA256(secret, upload_ikm, "ligpit-snap-v1 upload request")
upload_reply_key   = HKDF-SHA256(secret, upload_ikm, "ligpit-snap-v1 upload reply")

phone_proof  = HMAC-SHA256(phone_proof_key,  "ligpit-snap-v1 phone proof")
server_proof = HMAC-SHA256(server_proof_key, "ligpit-snap-v1 server proof")
```

The four keys are separate for each direction and purpose. Checking the phone
proof uses ring's constant-time `hmac::verify`.

Piece `index` uses the 12-byte nonce `00000000 || index as big-endian u64`
(for example index 1 is `000000000000000000000001`). The upload id is part of
`upload_ikm`, so every upload and direction has fresh keys and a nonce never
repeats under one key. The finished-upload reply uses index `4294967295`
(`0xffffffff`).

Associated data (`aad`):

```
piece aad = "ligpit-snap-v1 piece" || upload_id (16) || index (u32 BE) || pieces (u32 BE)
reply aad = "ligpit-snap-v1 reply" || upload_id (16) || index (u32 BE) || 0 (u32 BE)
```

For metadata (index 0) the `pieces` field in the aad is 0. For data pieces it
is the declared total number of data pieces.

## Pairing

1. `GET /api/hello` returns `{"s":"<hex S>"}`. It never contains the secret.
2. `POST /api/hello` with
   `{"c":"<hex C>","proof":"<hex phone_proof>"}`.
   - Correct: `{"proof":"<hex server_proof>"}` with status 200. The session is
     now paired with this phone's `C`; one phone at a time.
   - Wrong: status 403 `{"error":"wrong_proof"}`. Wrong proofs are counted per
     peer address; after five, that peer is refused with status 410
     `{"error":"too_many_attempts"}` while the session stays open for the phone.
   - A different `C` while already paired: status 409
     `{"error":"already_paired"}`.
3. The phone checks the server proof in constant time. Either side can now
   make the four keys.

A session ends and wipes its secret, keys and partial photos on `snap_stop`,
when the vault switches or the app closes, or after ten minutes without a
phone or with no activity. An import that has already started when the session
stops is allowed to finish and its phone still gets the one sealed answer; no
new photo is accepted after the stop. Five wrong proofs refuse only that peer
address; the session stays open for the real phone.

## Upload

An upload has a 16-byte `upload_id`, a metadata piece at index 0, and data
pieces at indices 1 through `pieces` in that order. Each data piece is at most
262,144 bytes (256 KiB) of plaintext; the last piece is the remainder. The
number of pieces is `ceil(size / 262144)` and must match between metadata and
actual pieces.

Metadata (index 0) is compact UTF-8 JSON sealed with `upload_request_key`,
nonce for index 0, piece aad for index 0:

```json
{"name":"receipt.jpg","type":"image/jpeg","size":3,"pieces":1}
```

`name` is 1 to 200 characters and has no slash, backslash, NUL or control
character. `type` is one of `image/jpeg`, `image/png`, `image/heic`,
`image/webp`. `size` is 1 byte through 20 MiB. `pieces` is 1 through 80.
The server refuses metadata over the photo limit or session limits before any
photo data is accepted. A session remembers at most 64 upload ids; a new id
after that is refused with status 429 `{"error":"too_many_photos"}`.

`POST /api/piece` with
`{"upload":"<hex upload_id>","index":<u32>,"data":"<hex sealed piece>"}`.
The server checks the tag and aad before keeping anything. A piece is accepted
only at the next expected index: a repeated index or a new upload reusing an
upload id is refused (`409` or `400`), an out-of-order index is refused
(`400`), a changed piece or wrong aad is refused (`400`), and a piece whose
decrypted length is not exactly what the size and index call for is refused.
The reply is `{"sealed":"<hex>"}`, sealed with `upload_reply_key`, nonce and
reply aad for that index, with plaintext `{"ok":true}`.

`POST /api/done` with `{"upload":"<hex upload_id>"}`. Every piece must have
arrived and the total length must equal `size`; otherwise status 400
`{"error":"bad_request"}` (cut uploads are refused). The server then checks
the first bytes: JPEG (`ff d8 ff`), PNG (`89 50 4e 47 0d 0a 1a 0a`), HEIC
(`ftyp` with `heic`, `heix`, `hevc`, `hevx`, `mif1` or `msf1`), or WebP
(`RIFF....WEBP`). The declared type must match the real type. Dimensions are
read from the header and more than 52,000,000 pixels (`decode::MAX_IMAGE_PIXELS`)
is refused. A session accepts at most 10 finished photos and 50 MiB in total
(including the 20 MiB photo cap).

On success the photo is written to a private temporary file and passed to the
same import a dropped file uses, so Inbox gets the usual name rules, duplicate
check, Undo record and never a half file. The temporary file and folder are
removed at once. The reply is `{"sealed":"<hex>"}` sealed with
`upload_reply_key`, index `0xffffffff`, with plaintext
`{"ok":true,"name":"<stored name>","bytes":<n>}`.

## HTTP rules

- The listener binds one chosen private IPv4 address (loopback allowed for
  tests; never `0.0.0.0` or a public address) on a free port. Automatic choice
  skips 100.64.0.0/10 carrier NAT and VPN addresses; an explicit choice may use it.
- Routes: `GET /`, `GET /app.js`, `GET /app.css`, `GET /api/hello` (challenge),
  `POST /api/hello` (proof), `POST /api/piece`, `POST /api/done`. Everything
  else is 404, including directory or file paths. There is no listing and no
  CORS header.
- `Host` must be exactly `<bound-ip>:<port>`; otherwise 400. If `Origin` is
  present it must be exactly `http://<bound-ip>:<port>`; otherwise 403.
- Every response has `Cache-Control: no-store`, the strict CSP
  `default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`,
  `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`,
  `Connection: close`, and no `Server` header.
- At most sixteen connections are served at once, and at most four from one
  peer address. Headers are limited to 8 KiB
  and dropped after 5 seconds without a complete header. A body is dropped
  10 seconds after its headers start. A declared body above one piece (600 KiB
  JSON) is refused with 413 before reading.
- `/`, `/app.js` and `/app.css` answer the page in `src/features/snap/phone/`,
  built into the app.
- The page takes the secret out of the address as soon as it has read it. It
  keeps `C` with `S` in `localStorage` (neither is secret), so scanning the same
  code again is not refused as a second phone. A reloaded page has no secret and
  asks to scan again.

## Error statuses

| Status | Meaning |
| --- | --- |
| 400 | Bad JSON, bad hex, unknown upload, bad piece, out of order, duplicate piece/upload, incomplete upload |
| 401 | No phone paired yet |
| 403 | Wrong phone proof |
| 409 | Another phone is already paired |
| 410 | Session stopped or expired, or this peer sent too many wrong proofs |
| 413 | Photo or piece too large, or too many pixels |
| 415 | File type not accepted |
| 429 | Ten photos, 50 MiB session limit or 64 upload ids reached |
| 404 | Any other path or method |

Errors are plain `{"error":"<code>"}` and never contain a secret, a proof,
a key or a photo name from another upload.

## Worked example

Fixed values:

```
secret    = 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f
S         = 202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f
C         = 404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f
upload_id = 606162636465666768696a6b6c6d6e6f
```

Keys and proofs:

```
phone_proof_key    = 77ee86a34cd6c0b5928126615fb15323ab105c6ee6e66f4cf3e906b0ad4d9def
server_proof_key   = 128e43102dc71ee2c5b37bb270003dd3a33784817f2c0b72995d461759abfd32
phone_proof        = 6b037d91dda3c115639f85640c6d8194fbb35038c530ae495fdf84804acc5cae
server_proof       = f04513fc3ecb770eb967475455fd0c1cc2a6d2af217344faff273c41053d50b4
upload_request_key = a3bd0c0ea1135067767167864d8754a86661f0ad64261c6019f1b12a488b653f
upload_reply_key   = 1355506999a359b4eb43ab9f45cf15b31dbe40f049b2f404e0309dc62ab919b2
```

Metadata piece (index 0, pieces 0 in aad):

```
plain  = 7b226e616d65223a22726563656970742e6a7067222c2274797065223a22696d6167652f6a706567222c2273697a65223a332c22706965636573223a317d
aad    = 6c69677069742d736e61702d7631207069656365606162636465666768696a6b6c6d6e6f0000000000000000
nonce  = 000000000000000000000000
sealed = 378990a48109a4ab0b2cb0d0b6fd97b5b580fb0f98585982a884903bab37b47760ec85551bd6a17a260b09220830156a1e8d86d8deb7380418923f4f7ba106898ec0a74934898a44008a3208aaa2
```

Data piece (index 1 of 1, three invented bytes `abc` = `616263`):

```
aad    = 6c69677069742d736e61702d7631207069656365606162636465666768696a6b6c6d6e6f0000000100000001
nonce  = 000000000000000000000001
sealed = 47b8e87ae87833a9823497e74bbd700d1af08f
```

Reply to piece 0 (`{"ok":true}` = `7b226f6b223a747275657d`):

```
aad    = 6c69677069742d736e61702d7631207265706c79606162636465666768696a6b6c6d6e6f0000000000000000
nonce  = 000000000000000000000000
sealed = 017a69ee14529ba6c1b7ea9a1de8d5501473a64ff5d1a7f3593197
```
