// Byte-building helpers for the real-app checks. Every paper made here is
// invented for tests: no real names, accounts, numbers or QR codes.
import { deflateSync, crc32 } from 'node:zlib';

function pdfEscape(text) {
  return String(text).replace(/\\/g, '\\\\').replace(/\(/g, '\\(').replace(/\)/g, '\\)');
}

/** Builds a small valid PDF with a real Helvetica text layer, one array of lines per page. */
export function buildPdf(pages) {
  if (!Array.isArray(pages) || pages.length === 0) throw new Error('a PDF needs at least one page');
  const objects = [];
  const add = (body) => {
    objects.push(body);
    return objects.length;
  };
  const catalog = add('<< /Type /Catalog /Pages 2 0 R >>');
  const pagesId = add('');
  const font = add('<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>');
  const kids = [];
  for (const lines of pages) {
    const pageId = objects.length + 1;
    const contentId = pageId + 1;
    let stream = 'BT\n/F1 14 Tf\n72 744 Td\n18 TL\n';
    for (const line of lines) stream += `(${pdfEscape(line)}) Tj\nT*\n`;
    stream += 'ET\n';
    const pageRef = add(
      `<< /Type /Page /Parent ${pagesId} 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 ${font} 0 R >> >> /Contents ${contentId} 0 R >>`,
    );
    if (pageRef !== pageId) throw new Error('PDF page object numbering changed');
    const contentRef = add(
      `<< /Length ${Buffer.byteLength(stream, 'latin1')} >>\nstream\n${stream}endstream`,
    );
    if (contentRef !== contentId) throw new Error('PDF content object numbering changed');
    kids.push(`${pageId} 0 R`);
  }
  objects[pagesId - 1] = `<< /Type /Pages /Kids [${kids.join(' ')}] /Count ${kids.length} >>`;

  const chunks = [Buffer.from('%PDF-1.4\n%\xE2\xE3\xCF\xD3\n', 'latin1')];
  const offsets = [0];
  let length = chunks[0].length;
  objects.forEach((body, index) => {
    offsets.push(length);
    const chunk = Buffer.from(`${index + 1} 0 obj\n${body}\nendobj\n`, 'latin1');
    chunks.push(chunk);
    length += chunk.length;
  });
  const xrefOffset = length;
  let xref = `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (let index = 1; index <= objects.length; index += 1) {
    xref += `${String(offsets[index]).padStart(10, '0')} 00000 n \n`;
  }
  xref += `trailer\n<< /Size ${objects.length + 1} /Root ${catalog} 0 R >>\nstartxref\n${xrefOffset}\n%%EOF\n`;
  chunks.push(Buffer.from(xref, 'latin1'));
  return Buffer.concat(chunks);
}

/** A two-page invented receipt with a text layer and a different second page. */
export function twoPageReceiptPdf() {
  return buildPdf([
    [
      'MAPLE CORNER MARKET',
      'OFFICIAL RECEIPT',
      'Receipt No. 2026-00042',
      'Date: 2026-03-14',
      'Item: Marmalade Jar',
      'Total: $6.50',
    ],
    [
      'MAPLE CORNER MARKET',
      'RETURN POLICY',
      'Keep this slip for your records.',
      'Page two of two.',
    ],
  ]);
}

/** A one-page invented receipt PDF whose item can be made unique per check. */
export function singlePageReceiptPdf(item = 'Marmalade Jar', receiptNo = '2026-00043') {
  return buildPdf([
    [
      'MAPLE CORNER MARKET',
      'OFFICIAL RECEIPT',
      `Receipt No. ${receiptNo}`,
      'Date: 2026-03-14',
      `Item: ${item}`,
      'Total: $6.50',
    ],
  ]);
}

function crc32Buffer(buffer) {
  if (typeof crc32 === 'function') return crc32(buffer) >>> 0;
  let value = 0xffffffff;
  for (let index = 0; index < buffer.length; index += 1) {
    value ^= buffer[index];
    for (let bit = 0; bit < 8; bit += 1) {
      value = (value >>> 1) ^ (0xedb88320 & -(value & 1));
    }
  }
  return (value ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  const typeAndData = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const checksum = Buffer.alloc(4);
  checksum.writeUInt32BE(crc32Buffer(typeAndData));
  return Buffer.concat([length, typeAndData, checksum]);
}

/**
 * A large invented RGB PNG with dark row-like blocks on light paper. It is
 * slow enough for the real OCR queue to still be reading when the window is
 * closed, and its seed makes each file's bytes different.
 */
export function readingTestPng(width = 3000, height = 4000, seed = 1) {
  const stride = width * 3 + 1;
  const raw = Buffer.alloc(stride * height);
  let at = 0;
  let state = (seed >>> 0) || 1;
  for (let y = 0; y < height; y += 1) {
    raw[at] = 0;
    at += 1;
    for (let x = 0; x < width; x += 1) {
      state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
      let value = 246 - ((x * 7 + y * 3) % 8);
      if (y % 26 > 6 && y % 26 < 20 && x > 80 && x < width - 80) {
        const cell = Math.floor((x - 80) / 18);
        const bit = (cell + Math.floor(y / 26) * 7 + seed) % 5 !== 0;
        if (bit && (x - 80) % 18 > 2 && (x - 80) % 18 < 13) value = 24 + (state & 31);
      }
      raw[at] = value;
      raw[at + 1] = value;
      raw[at + 2] = Math.min(255, value + 2);
      at += 3;
    }
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header[8] = 8;
  header[9] = 2;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk('IHDR', header),
    pngChunk('IDAT', deflateSync(raw, { level: 1 })),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}
