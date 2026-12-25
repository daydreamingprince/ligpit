// Pretend QR codes for the development page and tests. The pattern cannot be scanned: two
// corner squares, no timing or format data, and a band reading SAMPLE across it.
import { offerDrop } from '../features/qr/drop';
import type { LinkPreview, Marks, QrFound, QrKind, QrRecord } from '../features/qr/types';

export interface FakeQr {
  record: QrRecord;
  /** What is read from the picture again. Empty means it could not be read. */
  codes: QrFound[];
}

const NO_MARKS: Marks = { fixed_amount: null, looks_single_use: false, expiry: null };
const WHOLE = { x: 0, y: 0, width: 1, height: 1 };

export function fakeQr(
  id: string,
  kind: QrKind,
  person: string | null,
  app: string | null,
  details: string[],
  extra: { marks?: Partial<Marks>; link?: LinkPreview; unread?: boolean } = {},
): FakeQr {
  const labels = { kind, person_label: person, app_label: app, masked_details: details, marks: { ...NO_MARKS, ...extra.marks } };
  return {
    record: { version: 1, sha256: id, last_known_rel_path: `QR Codes/${kind}/${id}.png`, ...labels },
    codes: extra.unread ? [] : [{ box: WHOLE, ...labels, link: extra.link ?? null }],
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

/** The pretend core's QR commands. */
export function qrHandlers(codes: FakeQr[]) {
  const by = new Map(codes.map((code) => [code.record.sha256, code]));
  // The development page and browser visits ask for more with the address: qrnames, qrmany=200, qrdrop.
  const asked = codes.length ? new URLSearchParams(location.search) : new URLSearchParams();
  const add = (more: FakeQr[]) => more.forEach((code) => by.set(code.record.sha256, code));
  if (asked.has('qrnames')) add(sampleNames());
  if (asked.has('qrmany')) add(manyCodes(Number(asked.get('qrmany'))));
  if (asked.has('qrdrop')) {
    add(sampleDrop().filter((code) => !by.has(code.record.sha256)));
    const sha256s = sampleDrop().map((code) => code.record.sha256);
    offerDrop({ sha256s, undo: async () => sha256s.forEach((id) => by.delete(id)) });
  }
  const missing = () => Promise.reject({ code: 'notFound', message: 'Fake failure.' });
  return {
    qr_list: () => [...by.values()].map((code) => code.record),
    qr_open: (a: Record<string, unknown>) => {
      const code = by.get(a.sha256 as string);
      return code ? { codes: code.codes } : missing();
    },
    qr_image: (a: Record<string, unknown>) => {
      const code = by.get(a.sha256 as string);
      return code ? drawQr(code, a.maxPx as number) : missing();
    },
    qr_open_link: () => null,
    qr_set_labels: (a: Record<string, unknown>) => {
      const code = by.get(a.sha256 as string);
      if (!code) return missing();
      code.record = {
        ...code.record,
        kind: a.kind as QrKind,
        person_label: a.personLabel as string | null,
        app_label: a.appLabel as string | null,
      };
      return code.record;
    },
  };
}
