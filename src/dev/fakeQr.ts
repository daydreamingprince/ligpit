// Pretend QR codes for the development page and tests. The pattern cannot be scanned: two
// corner squares, no timing or format data, and a band reading SAMPLE across it.
import type { FileView, ImportedFile } from '../lib/ipc';
import { offerDrop } from '../features/qr/drop';
import type { LinkPreview, Marks, QrBox, QrFound, QrKind, QrRecord } from '../features/qr/types';

export interface FakeQr {
  /** Numeric index id used by qr_not_code and undo_filing. */
  id?: number;
  record: QrRecord;
  /** What is read from the picture again. Empty means it could not be read. */
  codes: QrFound[];
  /** A real QR picture path served by the dev page, for the scan proof only. */
  realPicture?: string;
}

const marksDefault = (): Marks => ({ fixed_amount: null, looks_single_use: false, expiry: null });
const WHOLE: QrBox = { x: 0, y: 0, width: 1, height: 1 };
// A real invented QR picture from the committed exam fixtures, for the scan proof.
const SCAN_PROOF_PNG = 'data:image/png;base64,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';

const KIND_FOLDER: Record<QrKind, string> = {
  payment: 'Payment',
  wifi: 'Wi-Fi',
  link: 'Link',
  contact: 'Contact',
  ticket_or_pass: 'Ticket or pass',
  event: 'Event',
  sign_in_code: 'Login code',
  other: 'Unknown',
};

export function fakeQr(
  id: string,
  kind: QrKind,
  person: string | null,
  app: string | null,
  details: string[],
  extra: { marks?: Partial<Marks>; link?: LinkPreview; unread?: boolean; realPicture?: string; containsSignIn?: boolean } = {},
): FakeQr {
  const marks = { ...marksDefault(), ...extra.marks };
  const labels = { kind, person_label: person, app_label: app, masked_details: details, marks };
  const codes: QrFound[] = extra.unread
    ? []
    : [{ box: WHOLE, ...labels, link: extra.link ?? null }];
  const containsSignIn = extra.containsSignIn ?? (kind === 'sign_in_code' || codes.some((code) => code.kind === 'sign_in_code'));
  return {
    record: {
      version: 1,
      sha256: id,
      last_known_rel_path: `QR Codes/${KIND_FOLDER[kind]}/${id}.png`,
      ...labels,
      contains_sign_in_code: containsSignIn,
    },
    codes,
    realPicture: extra.realPicture,
  };
}

const link = (host: string, address: string, flags: Partial<LinkPreview['flags']> = {}): LinkPreview => ({
  host,
  address,
  flags: { not_https: false, lookalike_letters: false, user_info_before_host: false, ...flags },
});

export const SAMPLE_QR = {
  titaPay: fakeQr('tita-pay', 'payment', 'Tita Sample', 'Sample Pay', ['account ending 0042']),
  titaBank: fakeQr('tita-bank', 'payment', 'Tita Sample', 'Example Bank', ['account ending 7719']),
  store: fakeQr('corner-store', 'payment', 'Corner Store Sample', 'Sample Pay', ['city: Port Ellery', 'account ending 3105'], {
    marks: { fixed_amount: { amount: '150.00', currency: 'PHP' } },
  }),
  wifi: fakeQr('home-wifi', 'wifi', 'Home Sample', null, ['security: WPA']),
  ticket: fakeQr('ferry', 'ticket_or_pass', 'Sample Ferry', 'Boarding pass', ['account ending 8820'], {
    marks: { looks_single_use: true, expiry: '2026-12-28' },
  }),
  link: fakeQr('school', 'link', 'Sample School', null, ['host: forms.school.example'], {
    link: link('forms.school.example', 'https://forms.school.example/enroll/2027?section=sample-b&ref=poster'),
  }),
  trick: fakeQr('parcel', 'link', 'Parcel notice', null, ['host: parcel.invalid'], {
    link: link('parcel.invalid', 'http://courier.example@parcel.invalid/track/sample', { not_https: true, user_info_before_host: true }),
  }),
  contact: fakeQr('kuya', 'contact', 'Kuya Example', null, ['email: k•••@post.example']),
  event: fakeQr('reunion', 'event', 'Sample Reunion', null, ['location: Port Ellery Hall'], { marks: { expiry: '2027-01-09' } }),
  login: fakeQr('mail-login', 'sign_in_code', null, 'Sample Mail', ['type: totp']),
  blurry: fakeQr('blurry', 'other', 'Blurry screenshot', null, [], { unread: true }),
  scan: fakeQr('scan-proof', 'link', 'Scan proof', null, ['host: ex.t'], {
    link: link('ex.t', 'https://ex.t/m'),
    realPicture: SCAN_PROOF_PNG,
  }),
  namelessLogin: fakeQr('nameless-login', 'sign_in_code', null, null, ['type: totp']),
} satisfies Record<string, FakeQr>;

const poster = fakeQr('poster', 'payment', 'Sample Canteen', 'Sample Pay', ['account ending 5521']);
const part = (of: FakeQr, x: number, y: number): QrFound => ({ ...of.codes[0]!, box: { x, y, width: 0.36, height: 0.257 } });
/** One paper with three codes on it. */
export const SAMPLE_POSTER: FakeQr = {
  record: poster.record,
  codes: [
    part(poster, 0.32, 0.17),
    part(fakeQr('p2', 'wifi', 'Canteen Guest', null, ['security: WPA']), 0.09, 0.62),
    part(fakeQr('p3', 'link', 'Canteen menu', null, ['host: menu.example'], { link: link('menu.example', 'https://menu.example/sample') }), 0.55, 0.62),
  ],
};

export const sampleCodes = (): FakeQr[] => [...Object.values(SAMPLE_QR), SAMPLE_POSTER];

const pay = (id: string, person: string, app: string, tail: string, city?: string) =>
  fakeQr(id, 'payment', person, app, [...(city ? [`city: ${city}`] : []), `account ending ${tail}`]);

/** Names that test the screens: accents, other scripts, very long, and two people with one name. */
export const sampleNames = (): FakeQr[] => [
  pay('nena', 'Aling Niña Peñafrancia', 'Sample Pay', '1180'),
  pay('hanako', '見本はなこ', 'Sample Pay', '2291'),
  pay('sara', 'مثال سارة', 'Example Bank', '3302'),
  pay('darya', 'Дарья Пример', 'Sample Pay', '4413'),
  pay('long', 'Maria Cristina Concepcion dela Cruz-Santos Example of the Corner Sample Sari-Sari', 'Example Savings and Cooperative Bank', '5524'),
  pay('maria-1', 'Maria Sample', 'Sample Pay', '6635', 'Port Ellery'),
  pay('maria-2', 'Maria Sample', 'Sample Pay', '7746', 'Larkspur'),
];

/** A made-up crowd, for timing: `count` payment codes under different invented names. */
export function manyCodes(count: number): FakeQr[] {
  const first = ['Abe', 'Bea', 'Caloy', 'Dina', 'Elmo', 'Fe', 'Gino', 'Hana', 'Ising', 'Jun'];
  return Array.from({ length: count }, (_, i) => pay(`many-${i}`, `${first[i % 10]} Sample ${i + 1}`, 'Sample Pay', String(1000 + i)));
}

/** One pretend drop: a mix of kinds, one with no name and one that cannot be read. */
export const sampleDrop = (): FakeQr[] => [
  ...[SAMPLE_QR.titaPay, SAMPLE_QR.titaBank, SAMPLE_QR.store, SAMPLE_QR.wifi, SAMPLE_QR.ticket, SAMPLE_QR.link, SAMPLE_QR.contact, SAMPLE_QR.event, SAMPLE_QR.login],
  fakeQr('nameless', 'payment', null, null, ['account ending 9051']),
  SAMPLE_QR.blurry,
];

const seedOf = (text: string) => [...text].reduce((n, c) => (n * 31 + c.charCodeAt(0)) % 2147483648, 7);

type Ctx = OffscreenCanvasRenderingContext2D | CanvasRenderingContext2D;

function pattern(c: Ctx, seed: number, left: number, top: number, size: number) {
  // 33 cells: 29 of pattern inside a white margin of two.
  const cell = Math.floor(size / 33);
  const at = (n: number) => (n + 2) * cell;
  const box = (x: number, y: number, w: number, h: number, fill: string) => {
    c.fillStyle = fill;
    c.fillRect(left + at(x), top + at(y), w * cell, h * cell);
  };
  c.fillStyle = '#fff';
  c.fillRect(left, top, cell * 33, cell * 33);
  let n = seed;
  for (let y = 0; y < 29; y += 1) {
    for (let x = 0; x < 29; x += 1) {
      n = (n * 1103515245 + 12345) % 2147483648;
      if ((x < 8 && y < 8) || (x > 20 && y < 8) || (y >= 12 && y < 17)) continue;
      if ((n >> 16) % 100 < 46) box(x, y, 1, 1, '#000');
    }
  }
  for (const x of [0, 22]) {
    box(x, 0, 7, 7, '#000');
    box(x + 1, 1, 5, 5, '#fff');
    box(x + 2, 2, 3, 3, '#000');
  }
  c.fillStyle = '#000';
  c.font = `700 ${cell * 4}px "IBM Plex Sans", sans-serif`;
  c.textAlign = 'center';
  c.fillText('SAMPLE', left + at(14.5), top + at(16));
}

/** Stands in for `qr_image`. */
export async function drawQr(qr: FakeQr, maxPx: number): Promise<ArrayBuffer> {
  if (qr.realPicture) {
    if (qr.realPicture.startsWith('data:')) {
      const encoded = atob(qr.realPicture.split(',')[1]!);
      return Uint8Array.from(encoded, (c) => c.charCodeAt(0)).buffer;
    }
    const answer = await fetch(qr.realPicture);
    if (answer.ok) return answer.arrayBuffer();
  }
  const paper = qr.codes.length > 1;
  const side = Math.max(1, Math.floor(maxPx / 33)) * 33;
  const canvas = document.createElement('canvas');
  // Never so small that the codes on a paper lose their cells.
  const tall = Math.max(maxPx, 720);
  canvas.width = paper ? Math.round(tall * 0.72) : side;
  canvas.height = paper ? tall : side;
  const c = canvas.getContext('2d')!;
  const id = qr.record.sha256;
  if (paper) {
    const { width: w, height: h } = canvas;
    c.fillStyle = '#FFFDF8';
    c.fillRect(0, 0, w, h);
    c.fillStyle = '#231F1A';
    c.textAlign = 'center';
    c.font = `600 ${h * 0.055}px "IBM Plex Sans", sans-serif`;
    c.fillText('Sample Canteen', w / 2, h * 0.09);
    c.font = `400 ${h * 0.024}px "IBM Plex Sans", sans-serif`;
    c.fillText('Pay here', w / 2, h * 0.135);
    c.fillText('Guest Wi-Fi', w * 0.27, h * 0.59);
    c.fillText('Menu', w * 0.73, h * 0.59);
    qr.codes.forEach((code, i) => pattern(c, seedOf(`${id}${i}`), code.box.x * w, code.box.y * h, code.box.width * w));
  } else if (!qr.codes.length) {
    const small = document.createElement('canvas');
    small.width = small.height = 45;
    pattern(small.getContext('2d')!, seedOf(id), 6, 6, 33);
    c.fillStyle = '#d9d5cc';
    c.fillRect(0, 0, side, side);
    c.globalAlpha = 0.6;
    c.drawImage(small, 0, 0, side, side);
  } else {
    pattern(c, seedOf(id), 0, 0, side);
  }
  // Not toBlob: browsers may hold its answer until they are idle, which would be timed as the app's.
  const encoded = atob(canvas.toDataURL('image/png').split(',')[1]!);
  return Uint8Array.from(encoded, (c) => c.charCodeAt(0)).buffer;
}

function slug(text: string): string {
  return text
    .replace(/&/g, ' and ')
    .replace(/[\\/:*?"<>|,]/g, '')
    .trim()
    .split(/\s+/)
    .filter(Boolean)
    .join('-');
}

function basename(path: string): string {
  return path.split('/').pop() ?? path;
}

function recordPath(record: Pick<QrRecord, 'kind' | 'person_label' | 'app_label'>, extension: string): string {
  const parts = [record.person_label, record.app_label].filter(Boolean).map((label) => slug(label!)).filter(Boolean);
  parts.push('QR');
  const raw = `${parts.join('_')}.${extension}`;
  const safe = raw.replace(/[\\/:*?"<>|]/g, '');
  return `QR Codes/${KIND_FOLDER[record.kind]}/${safe === '' ? `QR.${extension}` : safe}`;
}

export interface QrRegistry {
  handlers: Record<string, (a: Record<string, unknown>) => unknown>;
  list: () => QrRecord[];
  byId: (id: number) => FakeQr | undefined;
  bySha: (sha: string) => FakeQr | undefined;
  idOf: (sha: string) => number | undefined;
  add: (qr: FakeQr, id?: number) => FakeQr;
  removeById: (id: number) => FakeQr | undefined;
  viewOf: (qr: FakeQr) => FileView;
  setUndo: (id: number, undo: () => FileView | null) => void;
  undo: (id: number) => FileView | null;
  clearUndo: (id: number) => void;
  dropResults: (codes: FakeQr[]) => ImportedFile[];
}

const IMAGE_EXT = new Set(['png', 'jpg', 'jpeg', 'webp', 'tif', 'tiff', 'heic']);

function extOf(record: QrRecord): string {
  const name = basename(record.last_known_rel_path);
  const ext = name.includes('.') ? name.slice(name.lastIndexOf('.') + 1).toLowerCase() : 'png';
  return ext || 'png';
}

/** Creates a mutable pretend QR store and its command handlers. */
export function createQrRegistry(codes: FakeQr[]): QrRegistry {
  const byId = new Map<number, FakeQr>();
  const bySha = new Map<string, FakeQr>();
  const order: number[] = [];
  const undoers = new Map<number, () => FileView | null>();
  let nextId = 910_001;

  const viewOf = (qr: FakeQr): FileView => {
    const path = qr.record.last_known_rel_path;
    const ext = extOf(qr.record);
    return {
      id: qr.id ?? 0,
      path,
      filename: basename(path),
      sha256: qr.record.sha256,
      bytes: 1024,
      ext,
      shelf: null,
      year: null,
      date: null,
      store: null,
      item: null,
      dueDate: null,
      reminderNote: null,
      state: 'none',
      snoozedUntil: null,
      ocrState: 'done',
      ocrEngine: 'fake',
      ocrDetail: null,
      rotatedDeg: 0,
    };
  };

  const add = (qr: FakeQr, id?: number): FakeQr => {
    const known = bySha.get(qr.record.sha256);
    if (known) return known;
    const qrId = id ?? nextId++;
    qr.id = qrId;
    if (byId.has(qrId)) {
      let free = nextId;
      while (byId.has(free)) free += 1;
      nextId = free + 1;
      qr.id = free;
    }
    bySha.set(qr.record.sha256, qr);
    byId.set(qr.id!, qr);
    order.push(qr.id!);
    return qr;
  };
  codes.forEach((code) => add(code));

  const missing = () => Promise.reject({ code: 'notFound', message: 'This code picture isn’t in your Vault any more.' });
  const invalidLabel = (message = 'That name can’t be used. Check what you typed; a name can’t hold something secret from this code.') =>
    Promise.reject({ code: 'invalidLabel', message });

  const handlers: Record<string, (a: Record<string, unknown>) => unknown> = {
    qr_list: () => order.map((id) => byId.get(id)).filter(Boolean).map((code) => code!.record),
    qr_open: (a) => {
      const code = bySha.get(a.sha256 as string);
      if (!code || code.id === undefined) return missing();
      return { id: code.id, codes: code.codes };
    },
    qr_image: (a) => {
      const code = bySha.get(a.sha256 as string);
      return code ? drawQr(code, a.maxPx as number) : missing();
    },
    qr_open_link: (a) => {
      const code = bySha.get(a.sha256 as string);
      if (!code || code.id === undefined) return missing();
      const found = code.codes[a.code as number];
      if (!found?.link || !/^https?:\/\//i.test(found.link.address)) {
        return Promise.reject({ code: 'invalidLink', message: 'That link isn’t available.' });
      }
      return null;
    },
    qr_set_labels: (a) => {
      const code = bySha.get(a.sha256 as string);
      if (!code || code.id === undefined) return missing();
      const kind = a.kind as QrKind;
      const person = a.personLabel as string | null;
      const app = a.appLabel as string | null;
      if (!Object.values(KIND_FOLDER).includes(KIND_FOLDER[kind])) return invalidLabel();
      for (const value of [person, app]) {
        if (value !== null && (value.trim().length > 80 || /[\u0000-\u001f\u007f]/.test(value))) return invalidLabel();
      }
      const previous = structuredClone(code);
      const nextRecord: QrRecord = {
        ...code.record,
        kind,
        person_label: person && person.trim() ? person.trim() : null,
        app_label: app && app.trim() ? app.trim() : null,
      };
      if (nextRecord.contains_sign_in_code === undefined || nextRecord.contains_sign_in_code === null) {
        nextRecord.contains_sign_in_code = code.codes.some((each) => each.kind === 'sign_in_code');
      }
      nextRecord.last_known_rel_path = recordPath(nextRecord, extOf(code.record));
      // Avoid a collision with another code by adding a number.
      const existing = new Set([...bySha.values()].filter((other) => other.id !== code.id).map((other) => other.record.last_known_rel_path));
      if (existing.has(nextRecord.last_known_rel_path)) {
        const path = nextRecord.last_known_rel_path;
        const dot = path.lastIndexOf('.');
        for (let n = 2; ; n += 1) {
          const candidate = `${path.slice(0, dot)} (${n})${path.slice(dot)}`;
          if (!existing.has(candidate)) {
            nextRecord.last_known_rel_path = candidate;
            break;
          }
        }
      }
      const previousPath = code.record.last_known_rel_path;
      code.record = nextRecord;
      code.codes = code.codes.map((found) => ({
        ...found,
        kind,
        person_label: nextRecord.person_label,
        app_label: nextRecord.app_label,
      }));
      undoers.set(code.id, () => {
        const current = bySha.get(code.record.sha256);
        if (!current) return null;
        current.record = previous.record;
        current.codes = previous.codes;
        return viewOf(current);
      });
      void previousPath;
      return structuredClone(code.record);
    },
  };

  const dropResults = (items: FakeQr[]): ImportedFile[] =>
    items.map((code) => {
      const registered = bySha.get(code.record.sha256);
      const id = registered?.id ?? add(code).id!;
      return {
        sourceName: basename(code.record.last_known_rel_path),
        status: 'imported',
        path: code.record.last_known_rel_path,
        duplicateOf: null,
        sha256: code.record.sha256,
        bytes: 1024,
        id,
        code: null,
        message: null,
        inQrCodes: true,
      };
    });

  // The old development query links keep working by asking for a prepared drop.
  const asked = new URLSearchParams(typeof location === 'undefined' ? '' : location.search);
  if (asked.has('qrnames')) sampleNames().forEach((code) => add(code));
  if (asked.has('qrmany')) manyCodes(Number(asked.get('qrmany'))).forEach((code) => add(code));
  if (asked.has('qrdrop')) {
    const drop = sampleDrop().map((code) => bySha.get(code.record.sha256) ?? add(code));
    const results = dropResults(drop);
    offerDrop({
      sha256s: drop.map((code) => code.record.sha256),
      ids: results.map((result) => result.id!),
      undo: async () => {
        results.forEach((result) => byId.delete(result.id!));
        bySha.forEach((code, sha) => {
          if (!byId.has(code.id!)) bySha.delete(sha);
        });
        return { removed: results.map((result) => result.id!), stayed: [], message: null };
      },
    });
  }

  return {
    handlers,
    list: () => order.map((id) => byId.get(id)).filter(Boolean).map((code) => code!.record),
    byId: (id) => byId.get(id),
    bySha: (sha) => bySha.get(sha),
    idOf: (sha) => bySha.get(sha)?.id,
    add,
    removeById: (id) => {
      const code = byId.get(id);
      if (!code) return undefined;
      byId.delete(id);
      bySha.delete(code.record.sha256);
      const at = order.indexOf(id);
      if (at >= 0) order.splice(at, 1);
      undoers.delete(id);
      return code;
    },
    viewOf,
    setUndo: (id, undo) => void undoers.set(id, undo),
    undo: (id) => {
      const undo = undoers.get(id);
      if (!undo) return null;
      undoers.delete(id);
      return undo();
    },
    clearUndo: (id) => void undoers.delete(id),
    dropResults,
  };
}

/** The pretend core's QR commands, kept for callers that only need handlers. */
export function qrHandlers(codes: FakeQr[]) {
  return createQrRegistry(codes).handlers;
}

export { IMAGE_EXT };
