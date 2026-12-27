// Reads the text, page sizes and ink colours out of the PDFs Chromium writes.
// Enough for what the Money receipt prints: Flate streams, ToUnicode CMaps and text operators.
import { inflateSync } from 'node:zlib';

export interface PdfRun {
  text: string;
  /** Points from the left of the page. */
  x: number;
  /** Points from the top of the page. */
  top: number;
  size: number;
  color: string;
}

export interface PdfLine {
  text: string;
  top: number;
  runs: PdfRun[];
}

export interface PdfPage {
  width: number;
  height: number;
  runs: PdfRun[];
  lines: PdfLine[];
  text: string;
  /** Every ink colour set in the page's content, as "r,g,b". */
  colors: string[];
}

export interface PdfDocument {
  pages: PdfPage[];
  text: string;
  colors: string[];
}

type Matrix = [number, number, number, number, number, number];
type Font = { cmap: Map<string, string>; codeBytes: number };
type Token =
  | { kind: 'number'; value: number }
  | { kind: 'name'; value: string }
  | { kind: 'string'; bytes: Uint8Array }
  | { kind: 'op'; value: string }
  | { kind: 'array-start' }
  | { kind: 'array-end' }
  | { kind: 'dict-start' }
  | { kind: 'dict-end' };

const IDENTITY: Matrix = [1, 0, 0, 1, 0, 0];

/** outer(inner(p)): apply inner first, then outer. */
function compose(outer: Matrix, inner: Matrix): Matrix {
  const [oa, ob, oc, od, oe, of] = outer;
  const [ia, ib, ic, id, ie, if_] = inner;
  return [
    oa * ia + oc * ib,
    ob * ia + od * ib,
    oa * ic + oc * id,
    ob * ic + od * id,
    oa * ie + oc * if_ + oe,
    ob * ie + od * if_ + of,
  ];
}

const translate = (x: number, y: number): Matrix => [1, 0, 0, 1, x, y];

function latin1(bytes: Uint8Array): string {
  let out = '';
  for (let at = 0; at < bytes.length; at += 8192) {
    out += String.fromCharCode(...bytes.subarray(at, at + 8192));
  }
  return out;
}

function color(r: number, g: number, b: number): string {
  const one = (n: number) => (Math.abs(n) < 0.002 ? 0 : Math.abs(n - 1) < 0.002 ? 1 : Math.round(n * 1000) / 1000);
  return `${one(r)},${one(g)},${one(b)}`;
}

interface PdfObject {
  dict: string;
  stream: Uint8Array | null;
}

function readObjects(pdf: Buffer): Map<number, PdfObject> {
  const text = pdf.toString('latin1');
  const objects = new Map<number, PdfObject>();
  const header = /(\d+)\s+(\d+)\s+obj\b/g;
  let match: RegExpExecArray | null;
  while ((match = header.exec(text))) {
    const id = Number(match[1]);
    const start = match.index + match[0].length;
    const endObj = text.indexOf('endobj', start);
    const streamAt = text.indexOf('stream', start);
    if (streamAt !== -1 && (endObj === -1 || streamAt < endObj)) {
      let dict = text.slice(start, streamAt).trim();
      if (dict.endsWith('>>')) dict = dict.slice(0, -2).trim();
      let dataAt = streamAt + 6;
      if (text[dataAt] === '\r') dataAt += 1;
      if (text[dataAt] === '\n') dataAt += 1;
      const length = /\/Length\s+(\d+)\b/.exec(dict);
      let dataEnd: number;
      if (length) dataEnd = dataAt + Number(length[1]);
      else {
        dataEnd = text.indexOf('endstream', dataAt);
        while (dataEnd > dataAt && (text[dataEnd - 1] === '\r' || text[dataEnd - 1] === '\n')) dataEnd -= 1;
      }
      const raw = pdf.subarray(dataAt, dataEnd);
      const flate = /\/FlateDecode\b/.test(dict);
      let stream: Uint8Array | null;
      if (flate) {
        try {
          stream = inflateSync(raw);
        } catch {
          stream = null;
        }
      } else {
        stream = raw;
      }
      objects.set(id, { dict, stream });
      const after = text.indexOf('endobj', dataEnd);
      header.lastIndex = after === -1 ? text.length : after + 6;
    } else {
      const body = text.slice(start, endObj === -1 ? text.length : endObj).trim();
      objects.set(id, { dict: body, stream: null });
      header.lastIndex = endObj === -1 ? text.length : endObj + 6;
    }
  }
  return objects;
}

function refsIn(dict: string, key: string): number[] {
  const at = dict.indexOf(`/${key}`);
  if (at === -1) return [];
  const rest = dict.slice(at + key.length + 1);
  const array = /^\s*\[\s*([^\]]*)\]/.exec(rest);
  if (array) return [...array[1]!.matchAll(/(\d+)\s+0\s+R/g)].map((m) => Number(m[1]));
  const one = /^\s+(\d+)\s+0\s+R/.exec(rest);
  return one ? [Number(one[1])] : [];
}

function dictAfter(dict: string, key: string): string | null {
  const at = dict.indexOf(`/${key}`);
  if (at === -1) return null;
  let i = at + key.length + 1;
  while (i < dict.length && /\s/.test(dict[i]!)) i += 1;
  if (dict.startsWith('<<', i)) {
    let depth = 0;
    for (let j = i; j < dict.length - 1; j += 1) {
      if (dict.startsWith('<<', j)) {
        depth += 1;
        j += 1;
      } else if (dict.startsWith('>>', j)) {
        depth -= 1;
        j += 1;
        if (depth === 0) return dict.slice(i, j + 1);
      }
    }
    return null;
  }
  if (dict[i] === '[') {
    const end = dict.indexOf(']', i);
    return end === -1 ? null : dict.slice(i, end + 1);
  }
  const ref = /^(\d+)\s+0\s+R/.exec(dict.slice(i));
  if (ref) return ref[0];
  return null;
}

function hexValue(hex: string): number {
  return parseInt(hex, 16) || 0;
}

// ToUnicode targets are UTF-16BE code units, four hex digits each.
function unicodeFromHex(hex: string): string {
  let out = '';
  for (let i = 0; i + 3 < hex.length; i += 4) out += String.fromCharCode(parseInt(hex.slice(i, i + 4), 16));
  if (hex.length % 4 === 2) out += String.fromCharCode(parseInt(hex.slice(-2), 16));
  return out;
}

function parseCMap(cmap: string): Map<string, string> {
  const map = new Map<string, string>();
  for (const block of cmap.matchAll(/beginbfchar([\s\S]*?)endbfchar/g)) {
    const tokens = [...block[1]!.matchAll(/<([0-9A-Fa-f]+)>/g)].map((m) => m[1]!);
    for (let i = 0; i + 1 < tokens.length; i += 2) {
      map.set(tokens[i]!.toUpperCase(), unicodeFromHex(tokens[i + 1]!));
    }
  }
  for (const block of cmap.matchAll(/beginbfrange([\s\S]*?)endbfrange/g)) {
    const body = block[1]!;
    const tokens = [...body.matchAll(/<([0-9A-Fa-f]+)>|\[|\]/g)];
    for (let i = 0; i < tokens.length; i += 1) {
      const start = tokens[i]![1];
      if (!start || i + 1 >= tokens.length) continue;
      const end = tokens[i + 1]![1];
      if (!end) continue;
      i += 2;
      let target: string | null = null;
      if (tokens[i]?.[0] === '[') {
        i += 1;
        let at = i;
        const width = start.length;
        let from = hexValue(start);
        const to = hexValue(end);
        while (at < tokens.length && tokens[at]![0] === '<') {
          const code = from.toString(16).toUpperCase().padStart(width, '0');
          map.set(code, unicodeFromHex(tokens[at]![1]!));
          from += 1;
          at += 1;
          if (from > to) break;
        }
        while (at < tokens.length && tokens[at]![0] !== ']') at += 1;
        i = at;
      } else {
        target = tokens[i]?.[1] ?? null;
        if (!target) continue;
        const width = start.length;
        const from = hexValue(start);
        const to = hexValue(end);
        const base = unicodeFromHex(target);
        for (let n = from; n <= to; n += 1) {
          const code = n.toString(16).toUpperCase().padStart(width, '0');
          map.set(code, n === from ? base : base.slice(0, -1) + String.fromCharCode(base.charCodeAt(base.length - 1) + (n - from)));
        }
      }
    }
  }
  return map;
}

function fontFor(objects: Map<number, PdfObject>, id: number): Font {
  const dict = objects.get(id)?.dict ?? '';
  const cmap = refsIn(dict, 'ToUnicode')[0];
  const stream = cmap !== undefined ? objects.get(cmap)?.stream : undefined;
  const map = stream ? parseCMap(latin1(stream)) : new Map<string, string>();
  let codeBytes: number;
  const first = map.keys().next();
  if (!first.done) codeBytes = Math.max(1, first.value.length / 2);
  else codeBytes = /\/Subtype\s*\/Type0\b/.test(dict) ? 2 : 1;
  return { cmap: map, codeBytes };
}

function fontsFor(objects: Map<number, PdfObject>, pageDict: string): Map<string, Font> {
  const fonts = new Map<string, Font>();
  const resourceRef = refsIn(pageDict, 'Resources')[0];
  const resources = resourceRef !== undefined ? objects.get(resourceRef)?.dict ?? '' : dictAfter(pageDict, 'Resources') ?? pageDict;
  const fontValue = dictAfter(resources, 'Font') ?? '';
  const fontRef = /^(\d+)\s+0\s+R/.exec(fontValue.trim());
  const fontDict = fontRef ? objects.get(Number(fontRef[1]))?.dict ?? '' : fontValue;
  for (const match of fontDict.matchAll(/\/([A-Za-z0-9_.-]+)\s+(\d+)\s+0\s+R/g)) {
    fonts.set(match[1]!, fontFor(objects, Number(match[2])));
  }
  return fonts;
}

function tokenize(content: string): Token[] {
  const tokens: Token[] = [];
  let i = 0;
  const delimiters = new Set(['(', ')', '<', '>', '[', ']', '{', '}', '/', '%']);
  const isSpace = (c: string) => c === '\0' || c === '\t' || c === '\n' || c === '\f' || c === '\r' || c === ' ';
  const readLiteral = (): Uint8Array => {
    const out: number[] = [];
    let depth = 1;
    i += 1;
    while (i < content.length && depth > 0) {
      const c = content[i]!;
      if (c === '\\') {
        i += 1;
        const next = content[i]!;
        const simple: Record<string, number> = { n: 10, r: 13, t: 9, b: 8, f: 12, '(': 40, ')': 41, '\\': 92 };
        if (next in simple) {
          out.push(simple[next]!);
          i += 1;
        } else if (/[0-7]/.test(next)) {
          let oct = '';
          while (oct.length < 3 && /[0-7]/.test(content[i] ?? '')) oct += content[i++]!;
          out.push(parseInt(oct, 8) & 0xff);
        } else if (next === '\r') {
          i += 1;
          if (content[i] === '\n') i += 1;
        } else if (next === '\n') {
          i += 1;
        } else {
          if (i < content.length) out.push(content.charCodeAt(i) & 0xff);
          i += 1;
        }
      } else if (c === '(') {
        depth += 1;
        out.push(40);
        i += 1;
      } else if (c === ')') {
        depth -= 1;
        if (depth > 0) out.push(41);
        i += 1;
      } else {
        out.push(content.charCodeAt(i) & 0xff);
        i += 1;
      }
    }
    return Uint8Array.from(out);
  };
  while (i < content.length) {
    const c = content[i]!;
    if (isSpace(c)) {
      i += 1;
    } else if (c === '%') {
      while (i < content.length && content[i] !== '\n' && content[i] !== '\r') i += 1;
    } else if (c === '<') {
      if (content[i + 1] === '<') {
        tokens.push({ kind: 'dict-start' });
        i += 2;
      } else {
        const end = content.indexOf('>', i + 1);
        const hex = content.slice(i + 1, end === -1 ? content.length : end).replace(/\s+/g, '');
        const padded = hex.length % 2 ? `${hex}0` : hex;
        const bytes = new Uint8Array(padded.length / 2);
        for (let n = 0; n < bytes.length; n += 1) bytes[n] = parseInt(padded.slice(n * 2, n * 2 + 2), 16) || 0;
        tokens.push({ kind: 'string', bytes });
        i = end === -1 ? content.length : end + 1;
      }
    } else if (c === '>') {
      if (content[i + 1] === '>') tokens.push({ kind: 'dict-end' });
      i += content[i + 1] === '>' ? 2 : 1;
    } else if (c === '[') {
      tokens.push({ kind: 'array-start' });
      i += 1;
    } else if (c === ']') {
      tokens.push({ kind: 'array-end' });
      i += 1;
    } else if (c === '(') {
      tokens.push({ kind: 'string', bytes: readLiteral() });
    } else if (c === '/') {
      let j = i + 1;
      while (j < content.length && !isSpace(content[j]!) && !delimiters.has(content[j]!)) j += 1;
      tokens.push({ kind: 'name', value: content.slice(i + 1, j) });
      i = j;
    } else {
      let j = i;
      while (j < content.length && !isSpace(content[j]!) && !delimiters.has(content[j]!)) j += 1;
      const word = content.slice(i, j);
      if (/^[+-]?(?:\d+\.?\d*|\.\d+)$/.test(word)) tokens.push({ kind: 'number', value: Number(word) });
      else tokens.push({ kind: 'op', value: word });
      i = j;
    }
  }
  return tokens;
}

type Value = number | string | Uint8Array | Value[];

function decodeText(bytes: Uint8Array, font: Font | undefined): string {
  if (!font || font.cmap.size === 0) {
    let out = '';
    for (const b of bytes) out += String.fromCharCode(b);
    return out;
  }
  let out = '';
  for (let i = 0; i < bytes.length; i += font.codeBytes) {
    let hex = '';
    for (let n = 0; n < font.codeBytes; n += 1) hex += (bytes[i + n] ?? 0).toString(16).padStart(2, '0');
    const found = font.cmap.get(hex.toUpperCase());
    out += found ?? (font.codeBytes === 1 ? String.fromCharCode(bytes[i] ?? 0) : '');
  }
  return out;
}

interface PageState {
  ctm: Matrix;
  color: string;
  font: string;
  fontSize: number;
  leading: number;
  horizontal: number;
}

function pageText(content: string, fonts: Map<string, Font>, height: number) {
  const runs: PdfRun[] = [];
  const colors = new Set<string>();
  const stack: PageState[] = [];
  let state: PageState = { ctm: IDENTITY, color: color(0, 0, 0), font: '', fontSize: 0, leading: 0, horizontal: 1 };
  let lineMatrix: Matrix = IDENTITY;
  let textMatrix: Matrix = IDENTITY;
  let operands: Value[] = [];
  let array: Value[] | null = null;

  const push = (value: Value) => {
    if (array) array.push(value);
    else operands.push(value);
  };
  const num = (at: number) => Number(operands[operands.length - at] ?? 0);
  const isNum = (v: Value | undefined): v is number => typeof v === 'number';
  const show = (value: Value | undefined) => {
    const bytes = value instanceof Uint8Array ? value : null;
    if (!bytes) return;
    const text = decodeText(bytes, fonts.get(state.font));
    if (!text) return;
    const combined = compose(state.ctm, textMatrix);
    const size = state.fontSize * state.horizontal * Math.hypot(combined[2], combined[3]);
    runs.push({
      text,
      x: combined[4],
      top: height - combined[5],
      size: Math.round(size * 100) / 100,
      color: state.color,
    });
    // Advance the text matrix roughly: only matters if a stream shows twice without moving.
    const advance = [...text].length * state.fontSize * state.horizontal * 0.5;
    textMatrix = compose(textMatrix, translate(advance, 0));
  };

  for (const token of tokenize(content)) {
    if (token.kind === 'array-start') {
      array = [];
      continue;
    }
    if (token.kind === 'array-end') {
      const done = array ?? [];
      array = null;
      push(done);
      continue;
    }
    if (token.kind === 'dict-start' || token.kind === 'dict-end') continue;
    if (token.kind !== 'op') {
      if (token.kind === 'number') push(token.value);
      else if (token.kind === 'name') push(`/${token.value}`);
      else push(token.bytes);
      continue;
    }
    const op = token.value;
    if (op === 'q') {
      stack.push({ ...state });
    } else if (op === 'Q') {
      state = stack.pop() ?? state;
    } else if (op === 'cm') {
      if (operands.length >= 6) {
        const m = operands.slice(-6).map(Number) as Matrix;
        state.ctm = compose(state.ctm, m);
      }
    } else if (op === 'rg' || op === 'RG') {
      if (operands.length >= 3) {
        const c = color(num(3), num(2), num(1));
        colors.add(c);
        if (op === 'rg') state.color = c;
      }
    } else if (op === 'g' || op === 'G') {
      const v = num(1);
      const c = color(v, v, v);
      colors.add(c);
      if (op === 'g') state.color = c;
    } else if (op === 'k' || op === 'K') {
      if (operands.length >= 4) {
        const [c, m, y, k] = [num(4), num(3), num(2), num(1)];
        const rgb = color((1 - c) * (1 - k), (1 - m) * (1 - k), (1 - y) * (1 - k));
        colors.add(rgb);
        if (op === 'k') state.color = rgb;
      }
    } else if (op === 'BT') {
      textMatrix = IDENTITY;
      lineMatrix = IDENTITY;
    } else if (op === 'ET') {
      // nothing
    } else if (op === 'Tf') {
      const name = operands[operands.length - 2];
      const size = operands[operands.length - 1];
      if (typeof name === 'string') state.font = name.slice(1);
      if (isNum(size)) state.fontSize = size;
    } else if (op === 'Tm') {
      if (operands.length >= 6) {
        const m = operands.slice(-6).map(Number) as Matrix;
        textMatrix = m;
        lineMatrix = m;
      }
    } else if (op === 'Td' || op === 'TD') {
      if (operands.length >= 2) {
        const tx = num(2);
        const ty = num(1);
        lineMatrix = compose(lineMatrix, translate(tx, ty));
        textMatrix = lineMatrix;
        if (op === 'TD') state.leading = -ty;
      }
    } else if (op === 'T*') {
      lineMatrix = compose(lineMatrix, translate(0, -state.leading));
      textMatrix = lineMatrix;
    } else if (op === 'TL') {
      state.leading = num(1);
    } else if (op === 'Tj') {
      show(operands[operands.length - 1]);
    } else if (op === "'") {
      lineMatrix = compose(lineMatrix, translate(0, -state.leading));
      textMatrix = lineMatrix;
      show(operands[operands.length - 1]);
    } else if (op === '"') {
      state.horizontal = 1;
      state.leading = -num(1);
      lineMatrix = compose(lineMatrix, translate(0, -state.leading));
      textMatrix = lineMatrix;
      show(operands[operands.length - 1]);
    } else if (op === 'TJ') {
      const list = operands[operands.length - 1];
      if (Array.isArray(list)) {
        for (const part of list) if (part instanceof Uint8Array) show(part);
      }
    } else if (op === 'Do') {
      // Images and forms are not part of the receipt text.
    }
    operands = [];
  }

  runs.sort((a, b) => a.top - b.top || a.x - b.x);
  const lines: PdfLine[] = [];
  for (const run of runs) {
    const last = lines[lines.length - 1];
    if (last && Math.abs(run.top - last.top) <= 2.5) {
      last.runs.push(run);
    } else {
      lines.push({ text: '', top: run.top, runs: [run] });
    }
  }
  for (const line of lines) {
    line.runs.sort((a, b) => a.x - b.x);
    line.text = line.runs.map((run) => run.text).join('');
    line.top = Math.round(line.top * 100) / 100;
  }
  return { runs, lines, colors: [...colors] };
}

export function readPdf(pdf: Buffer): PdfDocument {
  const objects = readObjects(pdf);
  const catalog = [...objects.entries()].find(([, obj]) => /\/Type\s*\/Catalog\b/.test(obj.dict));
  const treeRoot = catalog ? refsIn(catalog[1].dict, 'Pages')[0] : undefined;
  const fallback = [...objects.entries()].find(([, obj]) => /\/Type\s*\/Pages\b/.test(obj.dict))?.[0];
  const pageIds: number[] = [];
  const boxes = new Map<number, string | null>();
  const boxIn = (dict: string) => /\/MediaBox\s*\[\s*([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s*\]/.exec(dict)?.[0] ?? null;
  const seen = new Set<number>();
  const collect = (id: number) => {
    if (seen.has(id)) return;
    seen.add(id);
    const obj = objects.get(id);
    if (!obj) return;
    const inherited = boxes.get(id) ?? null;
    const box = boxIn(obj.dict) ?? inherited;
    if (/\/Type\s*\/Pages\b/.test(obj.dict)) {
      for (const kid of refsIn(obj.dict, 'Kids')) {
        if (box) boxes.set(kid, box);
        collect(kid);
      }
    } else if (/\/Type\s*\/Page\b/.test(obj.dict)) {
      if (box) boxes.set(id, box);
      pageIds.push(id);
    }
  };
  if (treeRoot !== undefined) collect(treeRoot);
  else if (fallback !== undefined) collect(fallback);
  const pages: PdfPage[] = [];
  for (const id of pageIds) {
    const obj = objects.get(id);
    if (!obj) continue;
    const box = boxes.get(id)?.match(/\[\s*([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s*\]/);
    const width = box ? Number(box[3]) - Number(box[1]) : 0;
    const height = box ? Number(box[4]) - Number(box[2]) : 0;
    const content = refsIn(obj.dict, 'Contents')
      .map((ref) => objects.get(ref)?.stream)
      .filter((stream): stream is Uint8Array => !!stream)
      .map(latin1)
      .join('\n');
    const fonts = fontsFor(objects, obj.dict);
    const found = pageText(content, fonts, height);
    pages.push({
      width,
      height,
      runs: found.runs,
      lines: found.lines,
      text: found.lines.map((line) => line.text).join('\n'),
      colors: found.colors,
    });
  }
  return {
    pages,
    text: pages.map((page) => page.text).join('\n'),
    colors: [...new Set(pages.flatMap((page) => page.colors))],
  };
}
