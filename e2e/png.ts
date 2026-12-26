// A small PNG reader for the browser-test screenshots. Only what Chromium and WebKit write:
// 8-bit RGB or RGBA, not interlaced, no palette.
import { inflateSync } from 'node:zlib';

export interface Picture {
  width: number;
  height: number;
  /** RGBA rows, four bytes for each pixel. */
  data: Uint8Array;
}

const SIGNATURE = [137, 80, 78, 71, 13, 10, 26, 10];

export function readPng(buffer: Buffer): Picture {
  for (let i = 0; i < SIGNATURE.length; i += 1) {
    if (buffer[i] !== SIGNATURE[i]) throw new Error('Not a PNG');
  }
  let width = 0;
  let height = 0;
  let color = 0;
  const idat: Buffer[] = [];
  let at = 8;
  while (at < buffer.length) {
    const length = buffer.readUInt32BE(at);
    const kind = buffer.toString('ascii', at + 4, at + 8);
    const body = buffer.subarray(at + 8, at + 8 + length);
    if (kind === 'IHDR') {
      width = body.readUInt32BE(0);
      height = body.readUInt32BE(4);
      const depth = body[8];
      color = body[9]!;
      const interlace = body[12];
      if (depth !== 8 || (color !== 2 && color !== 6) || interlace !== 0) {
        throw new Error(`Unsupported PNG: depth ${depth}, colour ${color}, interlace ${interlace}`);
      }
    } else if (kind === 'IDAT') {
      idat.push(body);
    } else if (kind === 'IEND') break;
    at += 12 + length;
  }
  if (!width || !height) throw new Error('PNG has no size');
  const bytes = color === 6 ? 4 : 3;
  const raw = inflateSync(Buffer.concat(idat));
  const stride = width * bytes;
  const lines = new Uint8Array(stride * height);
  let from = 0;
  for (let y = 0; y < height; y += 1) {
    const filter = raw[from]!;
    from += 1;
    const row = raw.subarray(from, from + stride);
    from += stride;
    const out = y * stride;
    const previous = (y - 1) * stride;
    for (let x = 0; x < stride; x += 1) {
      const left = x >= bytes ? lines[out + x - bytes]! : 0;
      const up = y > 0 ? lines[previous + x]! : 0;
      const corner = y > 0 && x >= bytes ? lines[previous + x - bytes]! : 0;
      let value = row[x]!;
      if (filter === 1) value += left;
      else if (filter === 2) value += up;
      else if (filter === 3) value += (left + up) >> 1;
      else if (filter === 4) {
        const p = left + up - corner;
        const da = Math.abs(p - left);
        const db = Math.abs(p - up);
        const dc = Math.abs(p - corner);
        value += da <= db && da <= dc ? left : db <= dc ? up : corner;
      } else if (filter !== 0) throw new Error(`Unknown PNG filter ${filter}`);
      lines[out + x] = value & 0xff;
    }
  }
  const data = new Uint8Array(width * height * 4);
  for (let i = 0; i < width * height; i += 1) {
    const s = i * bytes;
    const d = i * 4;
    data[d] = lines[s]!;
    data[d + 1] = lines[s + 1]!;
    data[d + 2] = lines[s + 2]!;
    data[d + 3] = bytes === 4 ? lines[s + 3]! : 255;
  }
  return { width, height, data };
}

export function pixel(picture: Picture, x: number, y: number): [number, number, number, number] {
  const at = (Math.max(0, Math.min(picture.height - 1, y)) * picture.width + Math.max(0, Math.min(picture.width - 1, x))) * 4;
  return [picture.data[at]!, picture.data[at + 1]!, picture.data[at + 2]!, picture.data[at + 3]! / 255];
}
