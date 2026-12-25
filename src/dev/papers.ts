// Made-up papers for the development page and tests. Every name here is invented.
import type { DocKind, FileView, OcrState, Shelf, SuggestionView } from '../lib/ipc';
import { fileNameFor } from '../features/desk/format';

export type Art = 'warranty' | 'receipt' | 'bill' | 'idcard' | 'medical' | 'letter' | 'photo' | 'crumpled' | 'locked' | 'longReceipt';

export interface FakePaper {
  /** Its file is no longer on the disk. */
  gone?: boolean;
  art: Art;
  view: FileView;
  suggestion: SuggestionView;
  /** The total to print on the made-up page, so it agrees with the amount read from it. */
  total?: string;
}

export interface Sample {
  art: Art;
  kind: DocKind;
  item?: string;
  store?: string;
  date: string;
  shelf?: Shelf;
  ext?: string;
  ocr?: OcrState;
  detail?: string;
  remind?: string;
  doubts?: string[];
  altDate?: string;
  name?: string;
  /** The core's code check found a readable code on this picture. */
  hasQrCode?: boolean;
}

export const SAMPLES: Record<string, Sample> = {
  warranty: { art: 'warranty', kind: 'warranty', item: 'hedge trimmer', store: 'Harbourside', date: '2026-03-04', shelf: 'Warranties', remind: '2028-03-04' },
  receipt: { art: 'receipt', kind: 'receipt', item: 'groceries', store: 'Fennel & Rye', date: '2026-12-18', shelf: 'Receipts', ext: 'jpg' },
  bill: { art: 'bill', kind: 'bill', item: 'water', store: 'Meridian Water', date: '2026-12-03', shelf: 'Bills', remind: '2026-12-29' },
  idcard: { art: 'idcard', kind: 'id', item: 'resident pass', store: 'Valley of Nowhere', date: '2022-01-18', ext: 'jpg', remind: '2027-01-17' },
  medical: { art: 'medical', kind: 'medical', item: 'prescription', store: 'Juniper Street Pharmacy', date: '2026-12-18', shelf: 'Medical' },
  letter: { art: 'letter', kind: 'letter', item: 'tenancy letter', store: 'Ashgrove Housing', date: '2026-10-01', shelf: 'Important' },
  longReceipt: { art: 'longReceipt', kind: 'receipt', item: 'building supplies', store: 'Quay Hardware', date: '2026-12-11', shelf: 'Receipts', ext: 'jpg' },
  doubtful: { art: 'receipt', kind: 'receipt', item: 'paint and brushes', store: 'Quay Hardware', date: '2026-03-04', altDate: '2026-04-03', doubts: ['date'], shelf: 'Receipts', ext: 'jpg' },
  missing: { art: 'warranty', kind: 'warranty', store: 'Northlight', date: '2026-12-22', shelf: 'Warranties', doubts: ['date'] },
  unknown: { art: 'letter', kind: 'unknown', date: '2026-12-22', name: 'paper' },
  noText: { art: 'photo', kind: 'unknown', date: '2026-12-12', ext: 'jpg', ocr: 'noText', name: 'paper' },
  locked: { art: 'locked', kind: 'unknown', date: '2026-12-02', ocr: 'needsPassword', name: 'statement-november' },
  unreadable: { art: 'crumpled', kind: 'unknown', date: '2026-12-20', ext: 'jpg', ocr: 'failed', name: 'paper' },
  unsupported: { art: 'letter', kind: 'unknown', date: '2026-12-21', ext: 'txt', ocr: 'unsupported', detail: 'Ligpit can’t read this type of file.', name: 'shopping-list' },
  waiting: { art: 'photo', kind: 'unknown', date: '2026-12-19', ext: 'heic', ocr: 'waiting', detail: 'Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store to open this HEIC photo.', name: 'IMG-0412' },
  reading: { art: 'bill', kind: 'bill', item: 'power', store: 'Northlight', date: '2026-11-28', shelf: 'Bills', ocr: 'running', ext: 'jpg' },
  long: { art: 'warranty', kind: 'warranty', item: 'cordless hedge trimmer and carrying case', store: 'Harbourside Home and Garden Supply', date: '2026-03-04', shelf: 'Warranties', remind: '2028-03-04' },
};

/** A made-up SHA-256-shaped number: 64 lowercase hex digits, never a real file's hash. */
export const fakeSha = (name: string) => {
  let out = '';
  for (const ch of name) out += ch.charCodeAt(0).toString(16).padStart(2, '0');
  return out.slice(0, 64).padEnd(64, '0');
};

export function fake(id: number, key: string, overrides: Partial<Sample> = {}): FakePaper {
  const s: Sample = { ...SAMPLES[key]!, ...overrides };
  const ext = s.ext ?? 'pdf';
  const ocr = s.ocr ?? 'done';
  const scan = s.ocr && s.ocr !== 'running' && s.ocr !== 'queued';
  const original = s.ocr === 'needsPassword' || s.ocr === 'unsupported' ? `${s.name}.${ext}` : `IMG_${4800 + id}.${ext}`;
  const filename = s.name && (scan || s.kind === 'unknown')
    ? `${s.date}_${s.name}.${ext}`
    : fileNameFor(s.date, s.store ?? '', s.item ?? '', s.kind, ext);
  const view: FileView = {
    id, path: `Inbox/${original}`, filename: original, bytes: 40_000 + id, ext,
    shelf: null, year: null, date: null, store: null, item: null, dueDate: null, reminderNote: null, state: 'none',
    snoozedUntil: null, ocrState: ocr, ocrEngine: null, ocrDetail: s.detail ?? null, rotatedDeg: 0,
    sha256: fakeSha(`${s.art}-${id}`),
  };
  const suggestion: SuggestionView = {
    date: s.date, dateNeedsCheck: !!s.altDate, store: s.store ?? null, item: s.item ?? null, shelf: s.shelf ?? null, filename,
    reminder: s.remind ? { date: s.remind, kind: s.kind === 'warranty' || s.kind === 'bill' || s.kind === 'id' ? s.kind : 'other', source: 'explicitDate', isPast: false } : null,
    docKind: s.kind, doubtfulFields: [...(s.doubts ?? []), ...(s.shelf ? [] : ['shelf'])], altDate: s.altDate ?? null,
    ...(s.hasQrCode ? { hasQrCode: true } : {}),
  };
  return { art: s.art, view, suggestion };
}

const POOL = ['warranty', 'receipt', 'bill', 'idcard', 'medical', 'letter', 'doubtful', 'missing', 'noText', 'unreadable'];
const STORES = ['Cobble Cycles', 'Bright Row', 'Lanternline', 'Northlight', 'Juniper Home', 'Quay Lane', 'Port Ellery'];

/** `count` waiting papers built from the invented set. */
export function many(count: number): FakePaper[] {
  return Array.from({ length: count }, (_, i) => {
    if (i < 4) return fake(i + 1, POOL[i]!);
    const key = POOL[i % POOL.length]!;
    return fake(i + 1, key, SAMPLES[key]!.store ? { store: STORES[i % STORES.length]! } : {});
  });
}
