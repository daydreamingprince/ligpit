// A stand-in for the Rust core, used by tests and by the development page only.
import { emit } from '@tauri-apps/api/event';
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import {
  SHELVES, type AmountReading, type DocKind, type FileEdits, type FileView, type ImportedFile, type MoneyDirection, type MoneyPaperView, type OcrProgress, type OcrState, type Shelf, type ShelfSummary, type SnapReport, type SuggestionView, type VaultInspect, type VaultStatus,
} from '../lib/ipc';
import type { Book, BookPaper } from '../features/moneypage/core';
import { buildPaper } from '../features/desk/paperModel';
import { isCurrency, placesOf } from '../features/money/money';
import { moneyDemo, type MoneyDemo } from './moneyDemo';
import { fake, type FakePaper } from './papers';
import { PRETEND_PASSWORD } from '../features/pdftools/pretend';
import { fakeReminders, type FakeReminders } from '../features/reminders/fake';
import { createQrRegistry, drawQr, IMAGE_EXT, type FakeQr } from './fakeQr';

export type FakeFailure = string | { code: string; message?: string; after?: boolean };

export interface Scenario {
  status?: Partial<VaultStatus>;
  /** Whether the pretend main window is shown. False mirrors a login start. */
  windowVisible?: boolean;
  inbox?: FakePaper[];
  /** Files already in the drawers, per drawer, with the last filename. */
  shelves?: [number, string | null][];
  mute?: boolean;
  textSize?: number;
  syncKind?: VaultStatus['syncKind'];
  /** Commands that fail, with the error code, optional message, and whether the work still happened first. */
  failures?: Partial<Record<string, FakeFailure>>;

  dropped?: ImportedFile[];
  pageImage?: (paper: FakePaper, maxPx: number) => Promise<ArrayBuffer>;
  picked?: string | string[] | null;
  pageCount?: number;
  /** What `vault_inspect` says about a folder, by path. Others are new and writable. */
  folders?: Record<string, Partial<VaultInspect>>;
  /** Undo finds the old name taken. */
  nameTaken?: boolean;
  /** Papers returned by `recent_filings` before any typing. */
  recent?: FileView[];
  /** Names already taken outside Ligpit, as Shelf/Year/Filename. */
  takenNames?: string[];
  /** Amounts on filed papers, for the Money page. */
  money?: MoneyDemo;
  /** What `money_book` answers from, instead of `money`. Its doubles are taken as the ones the core found. */
  book?: Book;
  /** The person closes the Save dialog. */
  cancelSave?: boolean;
  reminders?: FakeReminders;
  /** Codes in the QR view. */
  qr?: FakeQr[];
  /** Shop names for the made-up papers in the drawers. */
  stores?: string[];
  /** Documents folder used by the folder picker and default Vault path. */
  documents?: string;
  /** Simulates a slow copy: one file lands every this many milliseconds, with progress events. */
  importDelayMs?: number;
  /** Simulates a slow PDF save: one page lands every this many milliseconds, with progress events. */
  pdfSaveDelayMs?: number;
  /** Every PDF save finds letter shapes left from pages left out and asks first. */
  pdfSaveWarning?: boolean;
  /** Papers Ligpit found in the folder instead of copying in. */
  onlyCopy?: number[];
  /** The drive has no Trash or Recycle Bin. */
  noTrash?: boolean;
}

export interface FakeSnap {
  /** What the Phone Snap window would see now. */
  state: () => SnapReport;
  /** Changes what the receiver reports, as the phone acts. */
  set: (partial: Partial<SnapReport>) => void;
  /** Adds a photo to the Inbox and returns its filename. */
  arrive: (name?: string) => string;
  /** Ends the current code without dropping what it brought. */
  expire: () => void;
}

export interface FakeCore {
  calls: { cmd: string; args: Record<string, unknown> }[];
  timings: { cmd: string; args: Record<string, unknown>; start: number; ms: number }[];
  filed: { id: number; edits: FileEdits }[];
  snap: FakeSnap;
  called: (cmd: string) => Record<string, unknown>[];
  drag: (type: 'enter' | 'leave' | 'drop', paths?: string[]) => Promise<void>;
  progress: (progress: Partial<OcrProgress>) => Promise<void>;
  add: (paper: FakePaper) => void;
  finishReading: (id: number) => Promise<void>;
  fail: (cmd: string, code: FakeFailure | null, message?: string) => void;
  /** Keeps a command unanswered until the returned function is called. */
  hold: (cmd: string) => () => void;
  /** Keeps the next call of a command unanswered until the returned function is called. */
  holdNext: (cmd: string) => () => void;
  /** How many background readings are still waiting to finish. */
  pending: () => number;
  /** Adds a name taken by another program after the first suggestion was shown. */
  externalTake: (shelf: Shelf, year: number, filename: string) => void;
  setStatus: (status: Partial<VaultStatus>) => void;
  setWindowVisible: (visible: boolean) => Promise<void>;
  inbox: () => number[];
}

const DOCUMENTS = '/made-up/Documents';

/** The stable codes' own sentences, copied from the Rust core's CommandError constants. */
export const FAILURE_MESSAGES: Record<string, string> = {
  noVault: 'Choose a folder for your Vault first.',
  vaultMissing: "This Vault folder isn't available. Reconnect the drive or choose another folder.",
  vaultUnavailable: "This Vault couldn't be opened. Choose another folder.",
  settingsUnreadable: "Settings couldn't be read. Choose a folder for your Vault.",
  outsideVault: 'That file is outside the Vault.',
  notFound: "This file isn't in the index any more.",
  fileMissing: "This file isn't here any more.",
  vaultChanged: 'The Vault changed. Try again.',
  undoUnavailable: "Couldn't undo. The file has since moved or changed, so it stays where it is.",
  undoPartial: 'Some new files were moved to the Trash, but not all. Try Undo again for the rest.',
  internal: 'Something went wrong. Try again.',
  shelfRequired: 'Choose a drawer first, keys 1 to 6.',
  invalidShelf: 'Choose one of the six drawers.',
  invalidDate: 'Enter a date as YYYY-MM-DD.',
  invalidName: 'Enter a name for this file.',
  notFiled: 'File this paper first, then move or rename it.',
  moveFailed: "This file couldn't be moved. Nothing was changed.",
  fileChanged: 'This file changed, so it was read again. Press File again.',
  fileInUse: 'This file is open in another app. Close it and try again.',
  metadataFailed: "This file's details couldn't be saved.",
  newerLigpit: "A newer Ligpit saved this paper's details. Update Ligpit to change it.",
  notDownloaded: "This file isn't downloaded yet. Download it and try again.",
  detailsWaiting: "This paper's details are still being matched. Try again after Ligpit checks the folder.",
  showFailed: "Couldn't show this file in its folder.",
  tooMany: 'Ask about at most 100 papers at once.',
  readFailed: "This file's text couldn't be read.",
  unreadable: "This file couldn't be opened.",
  needsPassword: 'This PDF needs its password.',
  wrongPassword: "That password didn't open this PDF.",
  pdfNotOpened: 'Ligpit could not open this PDF just now. Try again. The file has not changed.',
  pdfUnreadable: "This PDF couldn't be read.",
  pdfTooLarge: 'This PDF is bigger than 128 MB, so it cannot be opened here. The file has not changed.',
  pdfTooManyPages: 'This PDF has more than 5,000 pages, so it cannot be opened here. The file has not changed.',
  tooManyPdfsOpen: 'Too many PDFs are open here. Go back, choose fewer, and try again.',
  fileMoved: 'This PDF has moved or changed since it was listed.',
  pageOutOfRange: "This page isn't in the file.",
  needsFontWarning: 'Some letter shapes stay in the file.',
  removedContentRemains: 'Part of a page you left out may still be inside the new file, so Ligpit did not hand it over.',
  cannotRemoveSafely: 'Ligpit cannot remove pages from this PDF safely. Nothing was saved. Your PDF has not changed.',
  pageDamaged: 'A damaged page could not be copied. Nothing was saved. Remove that page and save again.',
  diskFull: 'The disk is full, so nothing was saved. Free some space, then save again.',
  cancelled: 'Cancelled. No new file was saved.',
  saveFailed: 'It could not be saved. No new file was made.',
  invalidSize: 'Choose a size between 1 and 3500 pixels.',
  unsupported: "Ligpit can't read this type of file.",
  noTrash: 'There’s no Trash on this drive, so nothing was removed. The file is where it was.',
  searchFailed: 'Search isn’t ready. Try again in a moment.',
  settingsWriteFailed: "Settings couldn't be saved. Try again.",
  openFailed: "Couldn't open that link.",
  loginStartRefused: "Your computer didn't allow that change.",
  loginStartNeedsApproval: 'Ligpit is turned off in System Settings. Turn it on under General → Login Items.',
  notInApplications: 'Ligpit must be in Applications first.',
  loginStartUnavailable: "Ligpit couldn't read that setting.",
};
const failure = (code: string, message = FAILURE_MESSAGES[code] ?? 'Fake failure.') => Promise.reject({ code, message });
/** Operations whose Rust error text differs from the shared sentence for the same code. */
const COMMAND_FAILURE_MESSAGES: Record<string, Record<string, string>> = {
  move_file: { fileChanged: 'This file changed, so nothing was moved.' },
  rename_file: { fileChanged: 'This file changed, so nothing was moved.' },
  remove_file: {
    fileChanged: 'Ligpit couldn’t remove this. Your file is unchanged.',
    moveFailed: 'Ligpit couldn’t remove this. Your file is unchanged.',
  },
  restore_removed: { moveFailed: 'Ligpit couldn’t put it back. Look for it in the Trash.' },
  save_pdfs: { fileMoved: 'A file was moved or changed since you chose it. Nothing was saved. Choose the papers again.' },
  undo_pdf_save: { moveFailed: 'Ligpit couldn’t remove this. Your file is unchanged.' },
};
const failureMessage = (cmd: string, code: string): string =>
  COMMAND_FAILURE_MESSAGES[cmd]?.[code] ?? FAILURE_MESSAGES[code] ?? 'Fake failure.';


const BIDI_CONTROLS = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g;
const WINDOWS_RESERVED = /^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]|COM¹|COM²|COM³|LPT¹|LPT²|LPT³|CONIN\$|CONOUT\$)$/;
const utf8Length = (text: string) => new TextEncoder().encode(text).length;
const splitExtension = (name: string): [string, string] => {
  const at = name.lastIndexOf('.');
  return at > 0 && at + 1 < name.length ? [name.slice(0, at), name.slice(at)] : [name, ''];
};
const takeBounded = (text: string, maxUnits: number, maxBytes: number): string => {
  let out = '';
  let units = 0;
  let bytes = 0;
  for (const ch of text) {
    const unitWidth = ch.length;
    const byteWidth = utf8Length(ch);
    if (units + unitWidth > maxUnits || bytes + byteWidth > maxBytes) break;
    out += ch;
    units += unitWidth;
    bytes += byteWidth;
  }
  return out;
};
/** Mirrors paths::truncate_component_to: keep the extension when it fits, else cut and clean up. */
const truncateComponent = (component: string, maxUnits: number, maxBytes: number): string => {
  if (maxUnits === 0 || maxBytes === 0) return '';
  if (component.length <= maxUnits && utf8Length(component) <= maxBytes) return component;
  const [stem, ext] = splitExtension(component);
  const extUnits = ext.length;
  const extBytes = utf8Length(ext);
  if (ext && extUnits < maxUnits && extBytes < maxBytes) {
    const stemUnits = maxUnits - extUnits;
    const stemBytes = maxBytes - extBytes;
    let cut = takeBounded(stem, stemUnits, stemBytes).trimEnd();
    if (!cut) cut = takeBounded('_', stemUnits, stemBytes);
    return `${cut}${ext}`;
  }
  let cut = takeBounded(component, maxUnits, maxBytes).replace(/[ .]+$/g, '');
  if (!cut) {
    cut = takeBounded('untitled', maxUnits, maxBytes);
    if (!cut) cut = takeBounded('_', maxUnits, maxBytes);
  }
  return cut;
};
const sanitizeBasic = (input: string): string => {
  const normalized = input.normalize('NFC');
  let replaced = '';
  for (const ch of normalized) {
    if (BIDI_CONTROLS.test(ch)) {
      BIDI_CONTROLS.lastIndex = 0;
      continue;
    }
    BIDI_CONTROLS.lastIndex = 0;
    const code = ch.codePointAt(0)!;
    const control = code <= 0x1f || (code >= 0x7f && code <= 0x9f);
    replaced += control || '<>:"/\\|?*'.includes(ch) ? ' ' : ch;
  }
  return replaced.split(/\s+/).filter(Boolean).join(' ').replace(/^[. ]+|[. ]+$/g, '');
};
const isWindowsReserved = (name: string): boolean => {
  const stem = (name.split('.')[0] ?? name).replace(/[ .]+$/g, '').toUpperCase();
  return WINDOWS_RESERVED.test(stem);
};
const sanitizeWithLimits = (input: string, maxUnits: number, maxBytes: number): string => {
  const basic = sanitizeBasic(input);
  let name = !basic || basic === '.' || basic === '..' ? 'untitled' : basic;
  if (isWindowsReserved(name)) name = `_${name}`;
  const truncated = truncateComponent(name, maxUnits, maxBytes);
  return truncated || truncateComponent('untitled', maxUnits, maxBytes);
};
/** Mirrors paths::sanitize_component (116 units / 251 bytes to leave room for " (2)"). */
export const sanitizeComponent = (input: string): string => sanitizeWithLimits(input, 116, 251);
/** Mirrors paths::sanitize_full_component. */
export const sanitizeFullComponent = (input: string): string => sanitizeWithLimits(input, 120, 255);
/** Mirrors files::normalize_requested_filename. */
export const normalizeRequestedFilename = (raw: string, originalExt: string): string => {
  const trimmed = raw.trim();
  if (!originalExt) return sanitizeComponent(trimmed);
  const suffix = `.${originalExt}`;
  if (trimmed.toLowerCase().endsWith(suffix.toLowerCase())) {
    const kept = sanitizeFullComponent(trimmed);
    return kept.toLowerCase().endsWith(suffix.toLowerCase()) ? kept : `untitled.${originalExt}`;
  }
  const combined = `${sanitizeComponent(trimmed)}.${originalExt}`;
  const again = sanitizeFullComponent(combined);
  return again === 'untitled' ? `untitled.${originalExt}` : again;
};
/** Mirrors paths::numbered_component. */
export const numberedComponent = (base: string, sequence: number, maxUnits = 120): string => {
  const cap = Math.min(maxUnits, 120);
  if (sequence <= 1) return truncateComponent(base, cap, 251);
  const suffix = ` (${sequence})`;
  const baseUnits = cap - suffix.length;
  const baseBytes = 255 - utf8Length(suffix);
  if (baseUnits <= 0 || baseBytes <= 0) return '';
  const fit = truncateComponent(base, baseUnits, baseBytes);
  if (!fit) return '';
  const [stem, ext] = splitExtension(fit);
  return `${stem}${suffix}${ext}`;
};
/** Mirrors paths::collision_key. */
export const collisionKey = (name: string): string =>
  name.normalize('NFC').toLowerCase().normalize('NFC').replace(/[ .]+$/g, '');

const canonicalShelf = (raw: unknown): Shelf | null => {
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim().toLowerCase();
  return SHELVES.find((shelf) => shelf.toLowerCase() === trimmed) ?? null;
};
const isValidDate = (raw: string): boolean => {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(raw)) return false;
  const [year, month, day] = raw.split('-').map(Number);
  const date = new Date(Date.UTC(year!, month! - 1, day!));
  return date.getUTCFullYear() === year && date.getUTCMonth() === month! - 1 && date.getUTCDate() === day;
};

let activeFake = 0;

export function installFakeCore(scenario: Scenario = {}): FakeCore {
  const installed = ++activeFake;
  const documents = scenario.documents ?? DOCUMENTS;
  const windows = documents.includes('\\') && !documents.includes('/');
  const joinPath = (parts: string[]) => parts.join(windows ? '\\' : '/');
  const papers = new Map((scenario.inbox ?? []).map((p) => [p.view.id, p]));
  let inbox: FileView[] = (scenario.inbox ?? []).map((p) => p.view);
  /** The OCR record's last answer, which stays readable while a re-reading is queued or running. */
  const textState = new Map<number, OcrState>();
  const rememberText = (view: FileView) => {
    if (['done', 'partial', 'noText', 'failed', 'needsPassword', 'unsupported'].includes(view.ocrState)) {
      textState.set(view.id, view.ocrState);
    }
  };
  for (const paper of papers.values()) rememberText(paper.view);
  const shelves: ShelfSummary[] = SHELVES.map((shelf, i) => ({
    shelf, key: i + 1, count: scenario.shelves?.[i]?.[0] ?? 0, lastFiledTitle: scenario.shelves?.[i]?.[1] ?? null,
  }));
  let status: VaultStatus = {
    state: 'ready', vault: joinPath([documents, 'Ligpit Vault']), syncKind: scenario.syncKind ?? null, code: null, message: null, recovery: [],
    ...scenario.status,
  };
  let mute = scenario.mute ?? false;
  let textSize = scenario.textSize ?? 100;
  const failures: Partial<Record<string, FakeFailure>> = { ...scenario.failures };
  const held: Partial<Record<string, Promise<void>>> = {};
  interface NextHold { used: boolean; done: boolean; promise: Promise<void>; release: () => void }
  const nextHolds: Partial<Record<string, NextHold[]>> = {};
  const pendingReadings = new Set<number>();
  let readingToken = 0;
  interface MovedPaper {
    /** The original Inbox view, used when undoing a filing. */
    view: FileView;
    shelf: Shelf;
    title: string | null;
    filename: string;
    date: string;
    year: number;
    store: string | null;
    item: string | null;
    current: FileView;
  }
  /** What each filing, move or rename would be undone to (one step back). */
  const moved = new Map<number, MovedPaper>();
  const taken = new Set((scenario.takenNames ?? []).map((name) => {
    const [shelf, year, ...rest] = name.split('/');
    return `${shelf}/${year}/${collisionKey(rest.join('/'))}`;
  }));
  const shown = new Map<number, { base: string; filename: string; shelf: Shelf | null; year: number }>();
  const filedUndo = new Map<number, { entry: MovedPaper; shelves: ShelfSummary[] }>();
  const exhaustedUndo = new Set<number>();
  // Made-up papers already in the drawers, so an opened drawer holds as many as it counts.
  const drawn = new Map<number, FakePaper>();
  const paperFor = (id: number) => papers.get(id) ?? drawn.get(id);
  /** Removed papers, with what it takes to put each one back. */
  const binned = new Map<number, { view: FileView; entry?: MovedPaper; waiting: boolean; title: string | null; reading: boolean; money?: FakeMoneyRecord }>();
  const cloneMoved = (entry: MovedPaper): MovedPaper => ({
    ...entry, view: { ...entry.view }, current: { ...entry.current },
  });
  const snapshotFiled = (id: number) => ({
    entry: cloneMoved(moved.get(id)!),
    shelves: shelves.map((shelf) => ({ ...shelf })),
  });
  const setLiveView = (id: number, view: FileView) => {
    const entry = moved.get(id);
    if (entry) {
      entry.current = view;
      const paper = paperFor(id);
      if (paper) {
        paper.view = {
          ...paper.view,
          rotatedDeg: view.rotatedDeg,
          ocrState: view.ocrState,
          ocrDetail: view.ocrDetail,
          ocrEngine: view.ocrEngine,
        };
        if (drawn.has(id)) drawn.set(id, paper);
        else if (papers.has(id)) papers.set(id, paper);
      }
      return;
    }
    const paper = paperFor(id);
    if (paper) {
      paper.view = view;
      if (drawn.has(id)) drawn.set(id, paper);
      else if (papers.has(id)) {
        papers.set(id, paper);
        inbox = inbox.map((file) => (file.id === id ? view : file));
      }
    }
  };
  const uniqueName = (shelf: Shelf, year: number, base: string, id: number): string => {
    const used = new Set<string>();
    for (const [otherId, entry] of moved) {
      if (otherId !== id && entry.shelf === shelf && entry.year === year) used.add(collisionKey(entry.filename));
    }
    for (const view of already(shelf)) {
      if (view.year === year && view.id !== id) used.add(collisionKey(view.filename));
    }
    for (const other of taken) {
      if (other.startsWith(`${shelf}/${year}/`)) used.add(other.slice(`${shelf}/${year}/`.length));
    }
    let candidate = base;
    let sequence = 2;
    while (used.has(collisionKey(candidate))) {
      candidate = numberedComponent(base, sequence++);
      if (!candidate) return base;
    }
    return candidate;
  };
  const INSIDE: Record<string, string> = {
    Receipts: 'receipt', Warranties: 'warranty', Bills: 'bill', IDs: 'idcard', Medical: 'medical', Important: 'letter',
  };
  const STORES = scenario.stores ?? ['Cobble Cycles', 'Juniper Home', 'Northlight', 'Port Ellery', 'Larkspur Walk', 'Quay Hardware'];
  // Mirrors FTS5 unicode61 with remove_diacritics 2 and the engine's prefix terms.
  const fold = (text: string) => text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
  const escapeHtml = (text: string) => text
    .replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;').replaceAll("'", '&#39;');
  const wordsOf = (text: string) => [...text.matchAll(/[\p{L}\p{N}]+/gu)];
  const tokensOf = (text: string) => wordsOf(text).map((match) => fold(match[0]));
  const marked = (text: string, terms: string[][], prefix: boolean) => {
    let out = '';
    let last = 0;
    for (const match of wordsOf(text)) {
      const token = fold(match[0]);
      const hit = terms.some((term) => term.length === 1 && (prefix ? token.startsWith(term[0]!) : token === term[0]!));
      if (!hit) continue;
      const at = match.index!;
      out += `${escapeHtml(text.slice(last, at))}<mark>${escapeHtml(match[0])}</mark>`;
      last = at + match[0].length;
    }
    return out + escapeHtml(text.slice(last));
  };
  const matchesTerms = (tokens: string[], terms: string[][], prefix: boolean) =>
    terms.every((term) => term.every((word) => tokens.some((token) => (prefix ? token.startsWith(word) : token === word))));
  const snippetFor = (text: string, terms: string[][], prefix: boolean) => {
    const words = wordsOf(text);
    const at = words.find((match) => {
      const token = fold(match[0]);
      return terms.some((term) => term.length === 1 && (prefix ? token.startsWith(term[0]!) : token === term[0]!));
    });
    if (!at) return '';
    const start = Math.max(0, at.index! - 20);
    const end = Math.min(text.length, at.index! + at[0].length + 60);
    return marked(text.slice(start, end), terms, prefix);
  };
  const editOptional = (edit: string | null | undefined, fallback: string | null | undefined) =>
    edit === undefined || edit === null ? fallback ?? null : edit.trim() || null;
  const already = (shelf: string): FileView[] => {
    const at = (SHELVES as readonly string[]).indexOf(shelf);
    const filedNow = [...moved.values()].filter((m) => m.shelf === shelf).length;
    const needed = Math.max(0, shelves[at]!.count - filedNow);
    const views: FileView[] = [];
    for (let i = 0; views.length < needed; i += 1) {
      const id = 10_000 * (at + 1) + i;
      if (moved.has(id) || binned.has(id)) continue;
      const date = new Date(Date.UTC(2026, 10, 28) - i * 23 * 86_400_000).toISOString().slice(0, 10);
      const made = drawn.get(id) ?? fake(id, INSIDE[shelf]!, { date, store: STORES[(i + at) % STORES.length] });
      drawn.set(id, made);
      const { filename } = made.suggestion;
      const year = Number(date.slice(0, 4));
      const shelved: FileView = {
        ...made.view, shelf: shelf as FileView['shelf'], date, year, filename, path: `${shelf}/${year}/${filename}`,
      };
      made.view = shelved;
      rememberText(shelved);
      views.push(shelved);
    }
    return views;
  };
  const sameAs = (view: FileView) =>
    [...inbox, ...[...moved.values()].map((m) => m.current)].filter((f) => f.id !== view.id && f.sha256 === view.sha256).length;
  const findDrawn = (id: number): { view: FileView; shelf: Shelf } | undefined => {
    for (const shelf of SHELVES) {
      const view = already(shelf).find((candidate) => candidate.id === id);
      if (view) return { view, shelf };
    }
    return undefined;
  };
  const resolveView = (id: number): FileView | undefined =>
    moved.get(id)?.current ?? paperFor(id)?.view ?? findDrawn(id)?.view;
  const ensureFiled = (id: number): MovedPaper | undefined => {
    const existing = moved.get(id);
    if (existing) return existing;
    const found = findDrawn(id);
    if (!found) return undefined;
    const view = found.view;
    const date = view.date ?? '';
    const entry: MovedPaper = {
      view: { ...view },
      shelf: found.shelf,
      title: null,
      filename: view.filename,
      date,
      year: view.year ?? Number(date.slice(0, 4)),
      store: view.store,
      item: view.item,
      current: { ...view },
    };
    moved.set(id, entry);
    return entry;
  };
  /** A paper in a drawer as filed, not as it was before. */
  const asKept = (id: number): FileView | undefined =>
    moved.get(id)?.current ?? findDrawn(id)?.view ?? resolveView(id);
  const openedPdfs = new Map<number, { path: string; sha256: string; bytes: number; pages: number }>();
  const pdfRows = (): { id: number; view: FileView }[] => {
    const rows = new Map<number, FileView>();
    const add = (view: FileView) => {
      if (binned.has(view.id) || rows.has(view.id) || view.ext.toLowerCase() !== 'pdf') return;
      rows.set(view.id, view);
    };
    for (const view of inbox) add(moved.get(view.id)?.current ?? view);
    for (const shelf of SHELVES) {
      for (const entry of moved.values()) if (entry.shelf === shelf) add(entry.current);
      for (const view of already(shelf)) add(view);
    }
    return [...rows.entries()].map(([id, view]) => ({ id, view }));
  };
  const parsePdfId = (raw: unknown): number | null => {
    if (typeof raw !== 'string' || !/^-?\d+$/.test(raw)) return null;
    const parsed = Number(raw);
    return Number.isSafeInteger(parsed) ? parsed : null;
  };
  const pdfFolder = (path: string) => {
    const at = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
    return at < 0 ? '' : path.slice(0, at);
  };
  const pdfName = (view: FileView) => {
    if (view.filename) return view.filename;
    const at = Math.max(view.path.lastIndexOf('/'), view.path.lastIndexOf('\\'));
    return at < 0 ? view.path : view.path.slice(at + 1);
  };
  // New PDF files saved in this fake core, kept per job for placement and Undo.
  interface PdfSaveJobState { cancelled: boolean; wake?: () => void }
  interface PdfSaveItem { folder: string; name: string }
  const pdfStashed = new Map<string, { files: { name: string; folder: string }[] }>();
  const pdfPlaced = new Map<string, { items: PdfSaveItem[] }>();
  const pdfCancelled = new Set<string>();
  const pdfActive = new Map<string, PdfSaveJobState>();
  const pdfFolderKey = (folder: string) => folder.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
  const pdfRefusal = (code: string) => ({ code, message: failureMessage('save_pdfs', code) });
  const pdfExistingNames = (folder: string): Set<string> => {
    const key = pdfFolderKey(folder);
    const names = new Set<string>();
    for (const { view } of pdfRows()) {
      if (pdfFolderKey(pdfFolder(view.path)) === key) names.add(collisionKey(pdfName(view)));
    }
    for (const job of pdfPlaced.values()) {
      for (const item of job.items) {
        if (pdfFolderKey(item.folder) === key) names.add(collisionKey(item.name));
      }
    }
    for (const raw of taken) {
      const at = raw.lastIndexOf('/');
      if (at >= 0 && pdfFolderKey(raw.slice(0, at)) === key) names.add(raw.slice(at + 1));
    }
    return names;
  };
  const placePdfRequests = (files: { name: string; folder: string }[]): PdfSaveItem[] => {
    const byFolder = new Map<string, Set<string>>();
    return files.map((file) => {
      const key = pdfFolderKey(file.folder);
      let used = byFolder.get(key);
      if (!used) {
        used = pdfExistingNames(file.folder);
        byFolder.set(key, used);
      }
      const preferred = normalizeRequestedFilename(file.name, 'pdf');
      let name = preferred;
      for (let sequence = 2; used.has(collisionKey(name)); sequence += 1) {
        const next = numberedComponent(preferred, sequence);
        if (!next) break;
        name = next;
      }
      used.add(collisionKey(name));
      return { folder: file.folder, name };
    });
  };
  const textOf = (id: number) => {
    const p = paperFor(id)!;
    return [p.suggestion.store, p.suggestion.item, 'Total 12.00', 'Keep this for your records.'].filter(Boolean).join('\n');
  };
  const scheduleReading = (id: number) => {
    const token = ++readingToken;
    pendingReadings.add(token);
    const finish = () => { pendingReadings.delete(token); };
    setTimeout(() => {
      if (installed !== activeFake) return finish();
      const view = resolveView(id);
      if (!view || view.ocrState !== 'queued') return finish();
      const running: FileView = { ...view, ocrState: 'running', ocrDetail: null };
      setLiveView(id, running);
      void core.progress({
        files: [{ relPath: running.path, state: 'running', detail: null }],
        total: 1, completed: 0, running: 1, queued: 0, waiting: 0, failed: 0,
      }).catch(() => undefined);
      setTimeout(() => {
        finish();
        if (installed !== activeFake) return;
        const current = resolveView(id);
        if (!current || current.ocrState !== 'running') return;
        const done: FileView = {
          ...current, ocrState: 'done', ocrDetail: null, ocrEngine: current.ocrEngine ?? 'fake',
        };
        textState.set(id, 'done');
        setLiveView(id, done);
        void core.progress({
          files: [{ relPath: done.path, state: 'done', detail: null }],
          total: 1, completed: 1, running: 0, queued: 0, waiting: 0, failed: 0,
        }).catch(() => undefined);
      }, 0);
    }, 0);
  };
  // Money records and typed currency answers, following the real core's rules.
  type FakeMoneyRecord = {
    totalMinor: string | null;
    places: number;
    currency: string | null;
    direction: MoneyDirection | null;
    amountNeedsCheck: boolean;
    source: 'read' | 'backfill' | 'typed';
    totalTyped: boolean | null;
    currencyTyped: boolean | null;
    docKind: 'receipt' | 'bill' | 'other';
    typedAt: number | null;
    directionAnswer: 'in' | 'out' | null;
    directionAt: number | null;
  };
  type PreparedMoney = {
    total?: string | null;
    currency?: string;
    direction?: MoneyDirection;
    hasMoney: boolean;
  };
  type MoneyEditError = { error: { code: string; message: string } };
  const moneyRecords = new Map<string, FakeMoneyRecord>();
  const filedMoneyUndo = new Map<number, { before?: FakeMoneyRecord; after?: FakeMoneyRecord }>();
  const moneySetUndo = new Map<number, { sha: string; previous?: FakeMoneyRecord; written: FakeMoneyRecord }>();
  let typedClock = 0;
  const MAX_I64 = 9223372036854775807n;
  const MIN_I64 = -9223372036854775808n;
  const moneyDocKindFor = (kind: DocKind): FakeMoneyRecord['docKind'] =>
    kind === 'receipt' || kind === 'warranty' || kind === 'medical'
      ? 'receipt'
      : kind === 'bill' ? 'bill' : 'other';
  const cloneRecord = (record: FakeMoneyRecord): FakeMoneyRecord => ({ ...record });
  const newMoneyRecord = (kind: DocKind): FakeMoneyRecord => ({
    totalMinor: null, places: 2, currency: null, direction: null, amountNeedsCheck: false,
    source: 'read', totalTyped: null, currencyTyped: null, docKind: moneyDocKindFor(kind), typedAt: null,
    directionAnswer: null, directionAt: null,
  });
  const canonicalTotal = (raw: string): string | null => {
    if (!/^(0|-?[1-9][0-9]*)$/.test(raw)) return null;
    const value = BigInt(raw);
    if (value > MAX_I64 || value < MIN_I64) return null;
    return value.toString();
  };
  const rescaleTotal = (
    totalMinor: string | null,
    fromPlaces: number,
    toPlaces: number,
  ): { totalMinor: string | null; changed: boolean } => {
    if (totalMinor === null || fromPlaces === toPlaces) return { totalMinor, changed: false };
    const canonical = canonicalTotal(totalMinor);
    if (canonical === null) return { totalMinor: null, changed: true };
    const value = BigInt(canonical);
    if (toPlaces > fromPlaces) {
      const scaled = value * 10n ** BigInt(toPlaces - fromPlaces);
      if (scaled > MAX_I64 || scaled < MIN_I64) return { totalMinor: null, changed: true };
      return { totalMinor: scaled.toString(), changed: false };
    }
    const divisor = 10n ** BigInt(fromPlaces - toPlaces);
    const quotient = value / divisor;
    const lossy = value % divisor !== 0n;
    return { totalMinor: quotient.toString(), changed: lossy };
  };
  const recordFromReading = (reading: AmountReading, kind: DocKind): FakeMoneyRecord => {
    const trimmed = reading.currency?.trim().toUpperCase() ?? null;
    const known = trimmed && isCurrency(trimmed) ? trimmed : null;
    const readingPlaces = known ? placesOf(known) : 2;
    const places = reading.currencyIsGuess || !known ? 2 : readingPlaces;
    const rescaled = rescaleTotal(reading.totalMinor, readingPlaces, places);
    return {
      totalMinor: rescaled.totalMinor,
      places,
      currency: reading.currencyIsGuess ? null : known,
      direction: reading.moneyDirection,
      amountNeedsCheck: reading.amountNeedsCheck || rescaled.changed,
      source: 'read',
      totalTyped: null,
      currencyTyped: null,
      docKind: moneyDocKindFor(kind),
      typedAt: null,
      directionAnswer: null,
      directionAt: null,
    };
  };
  const prepareMoneyEdits = (edits: FileEdits): { money: PreparedMoney } | MoneyEditError => {
    let total: string | null | undefined;
    let currency: string | undefined;
    let direction: MoneyDirection | undefined;
    if (edits.totalMinor !== undefined && edits.totalMinor !== null) {
      if (typeof edits.totalMinor !== 'string') {
        return { error: { code: 'invalidAmount', message: "That amount isn't valid." } };
      }
      if (edits.totalMinor === '') {
        total = null;
      } else {
        const canonical = canonicalTotal(edits.totalMinor);
        if (canonical === null) return { error: { code: 'invalidAmount', message: "That amount isn't valid." } };
        total = canonical;
      }
    }
    if (edits.currency !== undefined && edits.currency !== null) {
      if (typeof edits.currency !== 'string' || edits.currency.length !== 3 || !/^[A-Za-z]{3}$/.test(edits.currency)) {
        return { error: { code: 'invalidAmount', message: "That currency isn't valid." } };
      }
      const code = edits.currency.toUpperCase();
      if (!isCurrency(code)) return { error: { code: 'invalidAmount', message: "That currency isn't valid." } };
      currency = code;
    }
    if (edits.moneyDirection !== undefined && edits.moneyDirection !== null) {
      if (edits.moneyDirection === 'out' || edits.moneyDirection === 'in') {
        direction = edits.moneyDirection;
      } else if (edits.moneyDirection === 'notPayment' || (edits.moneyDirection as string) === 'not_payment') {
        direction = 'notPayment';
      } else {
        return { error: { code: 'invalidAmount', message: "That money direction isn't valid." } };
      }
    }
    return {
      money: {
        total,
        currency,
        direction,
        hasMoney: total !== undefined || currency !== undefined || direction !== undefined,
      },
    };
  };
  const setCurrencyOnRecord = (record: FakeMoneyRecord, raw: string | null, markTyped: boolean): MoneyEditError | null => {
    let nextCurrency: string | null = null;
    let nextPlaces = 2;
    if (raw !== null) {
      if (raw.length !== 3 || !/^[A-Za-z]{3}$/.test(raw)) {
        return { error: { code: 'invalidAmount', message: "That currency isn't valid." } };
      }
      const code = raw.toUpperCase();
      if (!isCurrency(code)) return { error: { code: 'invalidAmount', message: "That currency isn't valid." } };
      nextCurrency = code;
      nextPlaces = placesOf(code);
      if (nextPlaces > 4) return { error: { code: 'invalidAmount', message: "That currency isn't valid." } };
    }
    if (record.places > 4) return { error: { code: 'invalidAmount', message: "That amount isn't valid." } };
    const wasTyped = record.source === 'typed';
    if (nextCurrency === null) {
      record.typedAt = null;
      if (wasTyped) record.currencyTyped = false;
    }
    const mark = markTyped && nextCurrency !== null;
    if (mark) {
      if (!wasTyped && record.totalTyped === null) record.totalTyped = false;
      record.currencyTyped = true;
    }
    const setTyped = () => {
      if (mark) record.source = 'typed';
    };
    if (record.totalMinor === null) {
      record.currency = nextCurrency;
      record.places = nextPlaces;
      setTyped();
      return null;
    }
    const total = canonicalTotal(record.totalMinor);
    if (total === null) return { error: { code: 'invalidAmount', message: "That amount isn't valid." } };
    const value = BigInt(total);
    const oldPlaces = record.places;
    if (nextPlaces > oldPlaces) {
      const factor = 10n ** BigInt(nextPlaces - oldPlaces);
      const scaled = value * factor;
      if (scaled > MAX_I64 || scaled < MIN_I64) {
        return { error: { code: 'invalidAmount', message: "That amount isn't valid." } };
      }
      record.totalMinor = scaled.toString();
      record.places = nextPlaces;
      record.currency = nextCurrency;
      setTyped();
      return null;
    }
    if (nextPlaces < oldPlaces) {
      const divisor = 10n ** BigInt(oldPlaces - nextPlaces);
      if (value % divisor !== 0n) {
        record.currency = nextCurrency;
        record.amountNeedsCheck = true;
        setTyped();
        return null;
      }
      record.totalMinor = (value / divisor).toString();
      record.places = nextPlaces;
      record.currency = nextCurrency;
      setTyped();
      return null;
    }
    record.places = nextPlaces;
    record.currency = nextCurrency;
    setTyped();
    return null;
  };
  const applyMoneyEdits = (record: FakeMoneyRecord, prepared: PreparedMoney): MoneyEditError | null => {
    if (!prepared.hasMoney) return null;
    const wasTyped = record.source === 'typed';
    const oldTotalTyped = record.totalTyped ?? wasTyped;
    const oldCurrencyTyped = record.currencyTyped ?? wasTyped;
    record.source = 'typed';
    record.totalTyped = oldTotalTyped || prepared.total !== undefined;
    record.currencyTyped = oldCurrencyTyped || prepared.currency !== undefined;
    const totalEdited = prepared.total !== undefined;
    if (prepared.currency !== undefined) {
      if (totalEdited) {
        record.currency = prepared.currency;
        record.places = placesOf(prepared.currency);
      } else {
        const error = setCurrencyOnRecord(record, prepared.currency, true);
        if (error) return error;
      }
    }
    if (prepared.total !== undefined) {
      if (prepared.total === null) {
        record.totalMinor = null;
        record.amountNeedsCheck = false;
      } else {
        record.totalMinor = prepared.total;
        record.amountNeedsCheck = false;
        if (prepared.currency === undefined) {
          record.places = record.currency ? placesOf(record.currency) : 2;
        }
      }
    }
    if (prepared.direction !== undefined) record.direction = prepared.direction;
    return null;
  };
  const SHOP_KINDS = new Set([
    'pharmacy', 'pharmacies', 'drugstore', 'drugstores', 'chemist', 'chemists', 'apothecary', 'botica', 'farmacia',
    'bakery', 'bakeries', 'bakeshop', 'patisserie', 'cafe', 'cafes', 'cafeteria', 'coffee', 'coffeeshop',
    'clinic', 'clinics', 'hospital', 'hardware', 'hardwarestore', 'optical', 'optician', 'optics', 'store', 'shop',
  ]);
  const shopKey = (raw: string | null | undefined): string | null => {
    if (!raw) return null;
    let text = raw.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().trim();
    while (text.endsWith(')')) {
      const open = text.lastIndexOf('(');
      if (open < 0) break;
      text = text.slice(0, open).trim();
    }
    const branch = text.match(/^(.*?)\s+-\s+(.+)$/)
      ?? text.match(/^(.*?)\s+-(.+)$/)
      ?? text.match(/^(.*?)-\s+(.+)$/);
    if (branch) {
      const tailWords = branch[2]!.trim().split(/\s+/).map((word) => word.replace(/[^a-z]/g, ''));
      if (!tailWords.some((word) => SHOP_KINDS.has(word))) text = branch[1]!;
    }
    const words = text.replace(/[^\p{L}\p{N}]+/gu, ' ').trim().split(/\s+/).filter(Boolean);
    while (words.length > 0 && ['inc', 'corp', 'store'].includes(words[words.length - 1]!)) words.pop();
    return words.join(' ') || null;
  };
  const storeForSha = (sha: string): string | null => {
    for (const entry of moved.values()) {
      if (entry.current.sha256 === sha) return entry.current.store ?? entry.store ?? null;
    }
    for (const paper of papers.values()) {
      if (paper.view.sha256 === sha) return paper.suggestion.store ?? paper.view.store ?? null;
    }
    for (const paper of drawn.values()) {
      if (paper.view.sha256 === sha) return paper.suggestion.store ?? paper.view.store ?? null;
    }
    return null;
  };
  const typedChoices = (store: string | null) => {
    const wanted = shopKey(store);
    let shop: { currency: string; at: number } | null = null;
    let usual: { currency: string; at: number } | null = null;
    for (const [sha, record] of moneyRecords) {
      if (record.source !== 'typed' || record.currency === null || record.typedAt === null || record.currencyTyped === false) continue;
      const answer = { currency: record.currency, at: record.typedAt };
      if (!usual || answer.at > usual.at) usual = answer;
      if (wanted && shopKey(storeForSha(sha)) === wanted && (!shop || answer.at > shop.at)) shop = answer;
    }
    return { shop: shop?.currency ?? null, usual: usual?.currency ?? null };
  };
  const rememberedDirection = (store: string | null): 'in' | 'out' | null => {
    const wanted = shopKey(store);
    if (!wanted) return null;
    let newest: { answer: 'in' | 'out'; at: number } | null = null;
    for (const [sha, record] of moneyRecords) {
      if (record.source !== 'typed' || record.directionAt === null || record.directionAnswer === null) continue;
      if (shopKey(storeForSha(sha)) !== wanted) continue;
      if (!newest || record.directionAt > newest.at) newest = { answer: record.directionAnswer, at: record.directionAt };
    }
    return newest?.answer ?? null;
  };
  const REFUND_TITLE_LINES: string[][] = [
    ['refund'], ['refund', 'receipt'], ['refund', 'slip'], ['return', 'receipt'], ['return', 'slip'],
    ['credit', 'note'], ['credit', 'memo'], ['credit', 'adjustment'], ['cash', 'back'], ['cashback'],
    ['reversal'], ['chargeback'],
  ];
  const REFUND_POLICY_WORDS = new Set([
    'no', 'not', 'non', 'never', 'without', 'after', 'bawal', 'walang', 'hindi', 'policy', 'policies',
    'accepted', 'accept', 'processed', 'please', 'returnable', 'refundable', 'within', 'days', 'day',
    'weeks', 'week', 'months', 'month', 'years', 'year',
  ]);
  const REFUND_AMOUNT_WORDS = new Set([
    'total', 'amount', 'amt', 'due', 'sum', 'payable', 'refunded', 'issued', 'paid', 'tender',
  ]);
  const REFUND_STATUS_WORDS = new Set([
    'refunded', 'reversed', 'reversal', 'reversals', 'chargeback', 'chargebacks', 'returned',
  ]);
  const REFUND_WORDS = /\b(refunds?|refunded|refunding|returns?|returned|reimburse(?:d|ment)?|reembolso|reembolsado|reembolsar|devuelto|devuelta|devolucion|rembourse|remboursee|remboursement|erstattet|erstattung|ruckerstattet|ruckerstattung|rimborso|rimborsato|restituito|devolvido|devolvida|terugbetaling|terugbetaald|zwrot|zwrocono|refundacja|kembalikan|pengembalian|retourne|retournee|reintegro|reintegrado|返金|返金済|払戻|払戻し|払い戻し|환불|반품|คืนเงิน|استرداد|возврат|возвращено|返還|退款|退还|退回|반환|คืน)\b/iu;
  const namesRefundReturnOrReversal = (text: string, reading: AmountReading | null) => {
    for (const line of text.split(/\r?\n/)) {
      const words = line.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase()
        .split(/[^\p{L}\p{N}]+/u).filter(Boolean);
      if (!words.length) continue;
      const title = REFUND_TITLE_LINES.some((phrase) =>
        words.length === phrase.length && phrase.every((word, index) => words[index] === word));
      if (title) return true;
      const policy = words.some((word) => REFUND_POLICY_WORDS.has(word)
        || word.startsWith('nonrefund') || word.startsWith('nonreturn'));
      if (!policy && REFUND_WORDS.test(words.join(' '))) {
        const hasAmount = /\d/.test(line);
        if (hasAmount || words.some((word) => REFUND_AMOUNT_WORDS.has(word))) return true;
      }
      if (!policy && words.some((word) => REFUND_STATUS_WORDS.has(word))) return true;
    }
    return reading?.moneyDirection === 'in';
  };
  const paperWords = (paper: FakePaper, store: string | null, item: string | null) =>
    [store ?? paper.suggestion.store ?? '', item ?? paper.suggestion.item ?? ''].join('\n');
  const remembersDirectionAnswer = (
    kind: DocKind,
    words: string,
    store: string | null,
    reading: AmountReading | null,
  ) =>
    (kind === 'receipt' || kind === 'bill' || kind === 'warranty')
      && shopKey(store) !== null
      && !namesRefundReturnOrReversal(words, reading);
  const hasFailedPaymentStamp = (words: string) => words.split('\n').some((line) => {
    const clean = line.toLowerCase().replace(/[^a-z0-9]+/g, ' ').trim();
    return /^(void|voided|declined|cancelled|canceled)$/.test(clean)
      || /^(transaction|payment|card|sale) (void|voided|declined|cancelled|canceled|failed)$/.test(clean);
  });
  const readingForSha = (sha: string): AmountReading | null => {
    for (const paper of papers.values()) {
      if (paper.view.sha256 === sha && paper.suggestion.money) return paper.suggestion.money;
    }
    for (const paper of drawn.values()) {
      if (paper.view.sha256 === sha && paper.suggestion.money) return paper.suggestion.money;
    }
    return null;
  };
  const readingWithCurrency = (
    reading: AmountReading,
    currency: string,
    isGuess: boolean,
  ): AmountReading => {
    const current = reading.currency?.trim().toUpperCase() ?? null;
    const fromPlaces = current && isCurrency(current) ? placesOf(current) : 2;
    const rescaled = rescaleTotal(reading.totalMinor, fromPlaces, placesOf(currency));
    return {
      ...reading,
      totalMinor: rescaled.totalMinor,
      currency,
      currencyIsGuess: isGuess,
      amountNeedsCheck: reading.amountNeedsCheck || rescaled.changed,
    };
  };
  const readingWithChoices = (
    reading: AmountReading | null,
    kind: DocKind,
    store: string | null,
    rememberDirection: boolean,
    words: string,
  ): AmountReading | null => {
    if (!reading) return null;
    if (kind === 'id' || kind === 'letter') return null;
    const { shop, usual } = typedChoices(store);
    let next: AmountReading;
    if (reading.currency !== null && !reading.currencyIsGuess) next = { ...reading };
    else if (shop) next = readingWithCurrency(reading, shop, false);
    else if (usual && reading.currency === null) next = readingWithCurrency(reading, usual, true);
    else next = { ...reading };
    if (rememberDirection && next.moneyDirection === 'out'
      && rememberedDirection(store) === 'in' && !hasFailedPaymentStamp(words)) {
      next = { ...next, moneyDirection: 'in' };
    }
    return next;
  };
  const viewFromReading = (reading: AmountReading): AmountReading => {
    // As the core: a guessed currency is shown in hundredths, as its record will hold it.
    const record = reading.currencyIsGuess ? recordFromReading(reading, 'receipt') : null;
    return {
      totalMinor: record ? record.totalMinor : reading.totalMinor,
      currency: reading.currency,
      moneyDirection: reading.moneyDirection,
      amountNeedsCheck: record ? record.amountNeedsCheck : reading.amountNeedsCheck,
      currencyIsGuess: reading.currencyIsGuess,
    };
  };
  const viewFromRecord = (record: FakeMoneyRecord, reading: AmountReading | null): AmountReading => {
    const guess = record.currency === null && record.source !== 'typed' && reading?.currencyIsGuess
      ? reading.currency
      : null;
    // As the core: in the sure currency's places, or hundredths; the record is not touched.
    const shown = rescaleTotal(record.totalMinor, record.places, record.currency ? placesOf(record.currency) : 2);
    return {
      totalMinor: shown.totalMinor,
      currency: record.currency ?? guess,
      moneyDirection: record.direction,
      amountNeedsCheck: record.amountNeedsCheck || shown.changed,
      currencyIsGuess: guess !== null,
    };
  };
  const moneyPreview = (
    sha: string,
    kind: DocKind,
    prepared: PreparedMoney | null,
    store: string | null,
    rememberDirection: boolean,
    words: string,
  ): { view: AmountReading | null; record?: FakeMoneyRecord } | MoneyEditError => {
    const existing = moneyRecords.get(sha);
    const reading = readingWithChoices(readingForSha(sha), kind, store, rememberDirection, words);
    if (prepared?.hasMoney) {
      const record = existing
        ? cloneRecord(existing)
        : reading ? recordFromReading(reading, kind) : newMoneyRecord(kind);
      const error = applyMoneyEdits(record, prepared);
      if (error) return error;
      return { view: viewFromRecord(record, reading), record };
    }
    if (existing) {
      if (existing.docKind === 'other' && existing.totalMinor === null) return { view: null, record: existing };
      return { view: viewFromRecord(existing, reading), record: existing };
    }
    if (!reading) return { view: null };
    if (kind === 'unknown' && reading.totalMinor === null && !reading.currencyIsGuess) return { view: null };
    return { view: viewFromReading(reading) };
  };
  const describeOne = (id: number, edits?: FileEdits): SuggestionView | { error: { code: string; message: string } } => {
    if (binned.has(id)) return { error: { code: 'notFound', message: FAILURE_MESSAGES.notFound! } };
    const paper = paperFor(id);
    if (!paper) return { error: { code: 'notFound', message: FAILURE_MESSAGES.notFound! } };
    let prepared: PreparedMoney | null = null;
    if (edits !== undefined) {
      const chosenDate = typeof edits.date === 'string' ? edits.date.trim() : '';
      if (chosenDate && !isValidDate(chosenDate)) {
        return { error: { code: 'invalidDate', message: 'Enter a date as YYYY-MM-DD.' } };
      }
      const dueDate = typeof edits.dueDate === 'string' ? edits.dueDate.trim() : '';
      if (dueDate && !isValidDate(dueDate)) {
        return { error: { code: 'invalidDate', message: 'Enter a date as YYYY-MM-DD.' } };
      }
      const money = prepareMoneyEdits(edits);
      if ('error' in money) return money;
      prepared = money.money;
    }
    const live = moved.get(id)?.current;
    if (live) {
      paper.suggestion = {
        ...paper.suggestion,
        date: live.date ?? paper.suggestion.date,
        store: live.store ?? paper.suggestion.store,
        item: live.item ?? paper.suggestion.item,
        shelf: live.shelf ?? paper.suggestion.shelf,
      };
    }
    const ext = paper.view.ext;
    const date = edits?.date ?? paper.suggestion.date;
    const year = Number(date.slice(0, 4));
    const shelf = (edits?.shelf ?? paper.suggestion.shelf ?? null) as Shelf | null;
    const editDate = edits?.date ?? undefined;
    const editStore = edits?.store ?? undefined;
    const editItem = edits?.item ?? undefined;
    const reworded = edits !== undefined
      && (editDate !== undefined || editStore !== undefined || editItem !== undefined);
    const base = edits?.filename
      ? normalizeRequestedFilename(edits.filename, ext)
      : reworded
        ? buildPaper(paper.view, paper.suggestion, { date: editDate, store: editStore, item: editItem }, true).filename
        : paper.suggestion.filename;
    const filename = shelf ? uniqueName(shelf, year, base, id) : base;
    shown.set(id, { base, filename, shelf, year });
    const store = edits?.store !== undefined ? editOptional(edits.store, paper.suggestion.store) : paper.suggestion.store;
    const waiting = !moved.has(id) && paper.view.shelf === null;
    const money = moneyPreview(
      paper.view.sha256,
      paper.suggestion.docKind,
      prepared,
      store,
      waiting,
      paperWords(paper, store, paper.suggestion.item),
    );
    if ('error' in money) return money;
    return {
      ...paper.suggestion,
      date,
      store,
      item: edits?.item !== undefined ? editOptional(edits.item, paper.suggestion.item) : paper.suggestion.item,
      shelf,
      filename,
      baseFilename: base,
      money: money.view,
    };
  };
  // Phone Snap: one pretend receiver session at a time, with made-up codes and photos.
  const snapEmpty = (): SnapReport => ({ active: false, paired: false, receiving: null, refused: null, names: [] });
  let snapSession: SnapReport | null = null;
  let snapRound = 0;
  let snapPhotos = 0;
  let nextSnapId = Math.max(50000, ...[...papers.keys()].map((id) => id + 1));
  const snapSvg = (round: number) => {
    const size = 33;
    const finder = (x: number, y: number) => {
      for (const [left, top] of [[0, 0], [size - 7, 0], [0, size - 7]]) {
        const dx = x - left!;
        const dy = y - top!;
        if (dx >= -1 && dx <= 7 && dy >= -1 && dy <= 7) {
          const ring = Math.max(Math.abs(dx - 3), Math.abs(dy - 3));
          return ring <= 3 && ring !== 2;
        }
      }
      return null;
    };
    let seed = (11 + (round - 1) * 7919) % 2147483647;
    let d = '';
    for (let y = 0; y < size; y += 1) {
      for (let x = 0; x < size; x += 1) {
        seed = (seed * 48271) % 2147483647;
        if (finder(x, y) ?? seed % 100 < 46) d += `M${x} ${y}h1v1h-1z`;
      }
    }
    return `<svg viewBox="0 0 ${size} ${size}"><path d="${d}" fill="#000"/></svg>`;
  };
  const snapReport = (): SnapReport => (snapSession ? { ...snapSession, names: [...snapSession.names] } : snapEmpty());
  const snap: FakeSnap = {
    state: snapReport,
    set: (partial) => {
      const base = snapSession ?? { ...snapEmpty(), active: true };
      snapSession = {
        ...base,
        ...partial,
        names: partial.names ? [...partial.names] : [...base.names],
      };
    },
    arrive: (name) => {
      snapPhotos += 1;
      const id = nextSnapId++;
      const ext = name && /\.png$/i.test(name) ? 'png' : name && /\.jpe?g$/i.test(name) ? 'jpg' : 'jpg';
      const paper = fake(id, 'receipt', { date: '2026-12-27', store: 'Fennel & Rye', item: 'groceries', ext });
      const filename = name ?? `IMG_${2040 + snapPhotos}.jpg`;
      paper.view = { ...paper.view, filename, path: `Inbox/${filename}`, ext };
      paper.suggestion = { ...paper.suggestion, filename };
      papers.set(id, paper);
      inbox = [...inbox, paper.view];
      rememberText(paper.view);
      snapSession = {
        ...(snapSession ?? { ...snapEmpty(), active: true }),
        paired: true,
        receiving: null,
        refused: null,
        names: [...(snapSession?.names ?? []), filename],
      };
      return filename;
    },
    expire: () => {
      snapSession = {
        ...(snapSession ?? snapEmpty()),
        active: false,
        receiving: null,
      };
    },
  };
  const core: FakeCore = {
    calls: [],
    timings: [],
    filed: [],
    snap,
    called: (cmd) => core.calls.filter((c) => c.cmd === cmd).map((c) => c.args),
    drag: (type, paths = []) => emit(`tauri://drag-${type}`, { paths, position: { x: 100, y: 100 } }),
    progress: (p) => emit('ocr-progress', { files: [], total: 0, completed: 0, running: 0, queued: 0, waiting: 0, failed: 0, ...p }),
    add: (paper) => {
      papers.set(paper.view.id, paper);
      inbox = [...inbox, paper.view];
      rememberText(paper.view);
    },
    finishReading: async (id) => {
      const paper = papers.get(id)!;
      paper.view = { ...paper.view, ocrState: 'done' };
      textState.set(id, 'done');
      inbox = inbox.map((f) => (f.id === id ? paper.view : f));
      await core.progress({ files: [{ relPath: paper.view.path, state: 'done', detail: null }], total: 1, completed: 1 });
    },
    fail: (cmd, code, message) => {
      if (!code) delete failures[cmd];
      else if (typeof code === 'string') failures[cmd] = message ? { code, message } : code;
      else failures[cmd] = code;
    },
    hold: (cmd) => {
      let release!: () => void;
      held[cmd] = new Promise((resolve) => (release = resolve));
      return () => {
        delete held[cmd];
        release();
      };
    },
    holdNext: (cmd) => {
      const gate: NextHold = {
        used: false, done: false, promise: Promise.resolve(), release: () => {},
      };
      gate.promise = new Promise((resolve) => {
        gate.release = () => {
          gate.done = true;
          resolve();
        };
      });
      (nextHolds[cmd] ??= []).push(gate);
      return gate.release;
    },
    pending: () => pendingReadings.size,
    externalTake: (shelf, year, filename) => {
      taken.add(`${shelf}/${year}/${collisionKey(filename)}`);
    },
    setStatus: (next) => {
      status = { ...status, ...next };
    },
    setWindowVisible: (visible) => emit('window-visibility', visible),
    inbox: () => inbox.map((f) => f.id),
  };

  const choose = (path: string) => {
    status = { ...status, state: 'ready', vault: path, code: null, message: null, recovery: [] };
    return { vault: path, syncKind: status.syncKind };
  };
  /** Mirrors commands::session(): a chosen vault that is missing or unavailable refuses first. */
  const sessionRefusal = (): string | null => {
    if (status.state === 'noVault') return 'noVault';
    if (status.state === 'missing') return 'vaultMissing';
    if (status.state === 'error' && status.code !== 'settingsUnreadable') return status.code ?? 'vaultUnavailable';
    return null;
  };

  const reminderFiles = (shelf: Shelf): FileView[] => [
    ...already(shelf),
    ...[...moved.values()].filter((entry) => entry.shelf === shelf).map((entry) => entry.current),
  ];
  const qrRegistry = createQrRegistry(scenario.qr ?? []);
  const qrHandlers = qrRegistry.handlers;
  const handlers: Record<string, (args: Record<string, unknown>) => unknown> = {
    ...fakeReminders(scenario.reminders, reminderFiles),
    window_visibility_get: () => scenario.windowVisible ?? true,
    vault_status: () => status,
    vault_inspect: (a): VaultInspect => ({
      path: a.path as string, exists: false, writable: true, hasFiles: false, isVault: false,
      syncKind: scenario.syncKind ?? null, ...scenario.folders?.[a.path as string],
    }),
    vault_choose: (a) => choose(a.path as string),
    vault_use_existing: (a) => {
      const path = a.path as string;
      if (status.state === 'missing' && (!status.vault || status.vault === path)) return failure('vaultMissing');
      return choose(path);
    },
    get_settings: () => ({ vaultPath: status.vault, mute, textSize }),
    set_mute: (a) => {
      mute = a.mute as boolean;
      return { vaultPath: status.vault, mute, textSize };
    },
    set_text_size: (a) => {
      textSize = a.textSize as number;
      return { vaultPath: status.vault, mute, textSize };
    },
    list_inbox: () => inbox,
    snap_start: () => {
      snapRound += 1;
      snapSession = { active: true, paired: false, receiving: null, refused: null, names: [] };
      const lanAddress = '192.168.1.24';
      const port = 52840;
      const secret = String(snapRound % 100).padStart(2, '0').repeat(32).slice(0, 64);
      return {
        url: `http://${lanAddress}:${port}/#${secret}`,
        qrSvg: snapSvg(snapRound),
        lanAddress,
        addresses: [lanAddress],
        port,
        expiresAt: Math.floor(Date.now() / 1000) + 600,
      };
    },
    snap_report: () => snapReport(),
    snap_stop: () => {
      snapSession = null;
      return null;
    },
    list_pdfs: () => pdfRows().map(({ id, view }) => ({
      id: String(id),
      name: pdfName(view),
      folder: pdfFolder(view.path),
      pages: null,
      locked: false,
    })),
    get_pdf_paper_states: (a) => (a.ids as string[]).map((raw) => {
      const id = parsePdfId(raw);
      if (id === null) return { id: raw, pages: null, locked: false };
      const view = resolveView(id);
      if (!view || view.ext.toLowerCase() !== 'pdf') return { id: raw, pages: null, locked: false };
      const locked = view.ocrState === 'needsPassword';
      const gone = !!paperFor(id)?.gone;
      return {
        id: raw,
        pages: gone || locked ? null : scenario.pageCount ?? 1,
        locked,
      };
    }),
    open_pdf: (a) => {
      const id = parsePdfId(a.id);
      if (id === null) return failure('fileMoved');
      if (binned.has(id) || paperFor(id)?.gone) return failure('fileMoved');
      const view = resolveView(id);
      if (!view) return failure('fileMoved');
      if (view.ext.toLowerCase() !== 'pdf') return failure('pdfUnreadable');
      const locked = view.ocrState === 'needsPassword';
      if (locked && a.password !== PRETEND_PASSWORD) return failure('wrongPassword');
      const count = scenario.pageCount ?? 1;
      openedPdfs.set(id, { path: view.path, sha256: view.sha256, bytes: view.bytes, pages: count });
      return {
        pages: Array.from({ length: count }, (_, index) => ({ paper: String(id), index, damaged: false })),
        losses: locked ? ['password'] : [],
      };
    },
    get_pdf_page_image: (a) => {
      const maxPx = a.maxPx as number;
      if (typeof maxPx !== 'number' || !Number.isFinite(maxPx) || maxPx <= 0) return failure('invalidSize');
      const cap = Math.min(maxPx, 3500);
      const id = parsePdfId(a.id);
      if (id === null) return failure('notFound');
      const entry = openedPdfs.get(id);
      if (!entry) return failure('notFound');
      const page = a.page as number;
      if (typeof page !== 'number' || !Number.isInteger(page) || page < 0 || page >= entry.pages) {
        return failure('pageOutOfRange');
      }
      if (binned.has(id) || paperFor(id)?.gone) return failure('fileMoved');
      const view = resolveView(id);
      if (!view || view.path !== entry.path || view.sha256 !== entry.sha256 || view.bytes !== entry.bytes) {
        return failure('fileMoved');
      }
      const paper = paperFor(id);
      if (!paper) return failure('notFound');
      return scenario.pageImage ? scenario.pageImage({ ...paper, view }, cap) : failure('unreadable');
    },
    close_pdfs: (a) => {
      for (const raw of a.ids as string[]) {
        const id = parsePdfId(raw);
        if (id !== null) openedPdfs.delete(id);
      }
      return null;
    },
    save_pdfs: (a) => {
      const jobId = typeof a.jobId === 'string' ? a.jobId : '';
      const rawFiles = Array.isArray(a.files) ? a.files as { name?: unknown; folder?: unknown; pages?: unknown }[] : [];
      if (!jobId || pdfActive.has(jobId)) return failure('saveFailed');
      if (pdfCancelled.delete(jobId)) return failure('cancelled');
      pdfStashed.delete(jobId);
      if (!rawFiles.length) return failure('saveFailed');
      const files = rawFiles.map((file) => ({
        name: typeof file.name === 'string' ? file.name : '',
        folder: typeof file.folder === 'string' ? file.folder : '',
        pages: Array.isArray(file.pages) ? file.pages : [],
      }));
      const total = files.reduce((n, file) => n + file.pages.length, 0);
      if (!total) return failure('saveFailed');
      const state: PdfSaveJobState = { cancelled: false };
      pdfActive.set(jobId, state);
      const delay = scenario.pdfSaveDelayMs ?? 0;
      const settle = () => {
        pdfActive.delete(jobId);
        if (state.cancelled || pdfCancelled.has(jobId)) {
          pdfCancelled.delete(jobId);
          throw pdfRefusal('cancelled');
        }
        if (scenario.pdfSaveWarning) {
          pdfStashed.set(jobId, { files: files.map(({ name, folder }) => ({ name, folder })) });
          throw pdfRefusal('needsFontWarning');
        }
        const items = placePdfRequests(files);
        pdfPlaced.set(jobId, { items });
        return items.map((item) => item.name);
      };
      const waitStep = () => new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => { state.wake = undefined; resolve(); }, delay);
        state.wake = () => {
          clearTimeout(timer);
          state.wake = undefined;
          reject(pdfRefusal('cancelled'));
        };
      });
      const run = async () => {
        try {
          await emit('pdf-save-progress', { jobId, done: 0, total }).catch(() => undefined);
          if (state.cancelled) throw pdfRefusal('cancelled');
          for (let done = 1; done <= total; done += 1) {
            if (state.cancelled) throw pdfRefusal('cancelled');
            if (delay > 0) await waitStep();
            if (state.cancelled) throw pdfRefusal('cancelled');
            await emit('pdf-save-progress', { jobId, done, total }).catch(() => undefined);
          }
          return settle();
        } catch (error) {
          pdfActive.delete(jobId);
          throw error;
        }
      };
      return run();
    },
    place_pdf_save: (a) => {
      const jobId = typeof a.jobId === 'string' ? a.jobId : '';
      if (!jobId || pdfActive.has(jobId)) return failure('saveFailed');
      const wasCancelled = pdfCancelled.delete(jobId);
      const pending = pdfStashed.get(jobId);
      pdfStashed.delete(jobId);
      if (wasCancelled) return failure('cancelled');
      if (!pending) return failure('saveFailed');
      const items = placePdfRequests(pending.files);
      pdfPlaced.set(jobId, { items });
      return items.map((item) => item.name);
    },
    cancel_pdf_job: (a) => {
      const jobId = typeof a.jobId === 'string' ? a.jobId : '';
      if (!jobId) return null;
      const active = pdfActive.get(jobId);
      if (active) {
        active.cancelled = true;
        active.wake?.();
        return null;
      }
      pdfStashed.delete(jobId);
      pdfCancelled.add(jobId);
      return null;
    },
    undo_pdf_save: (a) => {
      const jobId = typeof a.jobId === 'string' ? a.jobId : '';
      if (!jobId) return failure('undoUnavailable');
      if (scenario.noTrash) return failure('noTrash');
      const placed = pdfPlaced.get(jobId);
      if (!placed) return failure('undoUnavailable');
      pdfPlaced.delete(jobId);
      return placed.items.map((item) => item.name);
    },
    shelf_summary: () => shelves.map((s) => ({ ...s })),
    suggest_file: (a) => {
      const described = describeOne(a.id as number, a.edits as FileEdits | undefined);
      if ('error' in described) return failure(described.error.code, described.error.message);
      return described;
    },
    describe_files: (a) => {
      const ids = a.ids as number[];
      if (ids.length > 100) return failure('tooMany');
      return ids.map((id) => {
        const described = describeOne(id);
        return 'error' in described
          ? { id, suggestion: null, error: described.error }
          : { id, suggestion: described, error: null };
      });
    },
    file_file: (a) => {
      const id = a.id as number;
      if (qrRegistry.byId(id)) return failure('notPaper', 'This is a QR code picture. Use QR codes to change its name or kind.');
      const edits = (a.edits ?? {}) as FileEdits;
      if (binned.has(id)) return failure('notFound');
      // A paper already in a drawer is answered with itself, before any edit is looked at.
      if (!inbox.some((file) => file.id === id)) {
        const filedBefore = moved.get(id)?.current ?? findDrawn(id)?.view;
        if (filedBefore) return { file: filedBefore, from: filedBefore.path };
      }
      const paper = papers.get(id);
      if (!paper) return failure('notFound');
      const shelfInput = typeof edits.shelf === 'string' ? edits.shelf.trim() : '';
      if (!shelfInput) return failure('shelfRequired');
      const shelf = canonicalShelf(shelfInput);
      if (!shelf) return failure('invalidShelf');
      const chosenDate = typeof edits.date === 'string' ? edits.date.trim() : '';
      if (chosenDate && !isValidDate(chosenDate)) return failure('invalidDate');
      const dueInput = edits.dueDate === undefined || edits.dueDate === null
        ? undefined
        : String(edits.dueDate).trim();
      if (dueInput !== undefined && dueInput !== '' && !isValidDate(dueInput)) return failure('invalidDate');
      const noteInput = edits.reminderNote === undefined || edits.reminderNote === null
        ? undefined
        : String(edits.reminderNote);
      if (noteInput !== undefined) {
        const trimmed = noteInput.trim();
        if (trimmed.includes('\0') || new TextEncoder().encode(trimmed).length > 8 * 1024) {
          return failure('invalidNote', 'That note is too long or has an unsupported character.');
        }
      }
      const preparedResult = prepareMoneyEdits(edits);
      if ('error' in preparedResult) return failure(preparedResult.error.code, preparedResult.error.message);
      const preparedMoney = preparedResult.money;
      if (paper.gone) {
        inbox = inbox.filter((file) => file.id !== id);
        papers.delete(id);
        return failure('fileMissing');
      }
      const summary = shelves.find((s) => s.shelf === shelf)!;
      const date = chosenDate || paper.suggestion.date;
      const year = Number(date.slice(0, 4));
      // Like the real core, changed words make a new name: the one shown under "Saved as".
      const typedDate = typeof edits.date === 'string' ? edits.date : undefined;
      const typedStore = edits.store === null ? undefined : edits.store;
      const typedItem = edits.item === null ? undefined : edits.item;
      const reworded = typedDate !== undefined || typedStore !== undefined || typedItem !== undefined;
      const typedName = typeof edits.filename === 'string' ? edits.filename.trim() : '';
      const base = typedName
        ? normalizeRequestedFilename(typedName, paper.view.ext)
        : reworded
          ? buildPaper(paper.view, paper.suggestion, { date: typedDate, store: typedStore, item: typedItem }, true).filename
          : paper.suggestion.filename;
      const stored = shown.get(id);
      const exact = typedName
        ? base
        : stored && stored.base === base && stored.shelf === shelf && stored.year === year
          ? stored.filename
          : null;
      const owner = (name: string): 'own' | 'other' | null => {
        if (taken.has(`${shelf}/${year}/${collisionKey(name)}`)) return 'other';
        for (const [otherId, entry] of moved) {
          if (otherId !== id && entry.shelf === shelf && entry.year === year
            && collisionKey(entry.filename) === collisionKey(name)) return 'own';
        }
        for (const view of already(shelf)) {
          if (view.year === year && view.id !== id && collisionKey(view.filename) === collisionKey(name)) return 'other';
        }
        return null;
      };
      let filename: string;
      if (exact !== null) {
        const takenBy = owner(exact);
        if (takenBy === 'other') return failure('filenameTaken');
        if (takenBy === 'own') {
          const numberingBase = stored?.base ?? base;
          filename = uniqueName(shelf, year, numberingBase, id);
        } else {
          filename = exact;
        }
      } else {
        filename = uniqueName(shelf, year, base, id);
      }
      const store = editOptional(typedStore, paper.suggestion.store);
      const item = editOptional(typedItem, paper.suggestion.item);
      const suggestionDue = paper.suggestion.reminder?.isPast ? null : paper.suggestion.reminder?.date ?? null;
      const dueDate = dueInput === undefined ? suggestionDue : dueInput || null;
      const state = dueDate !== null && paper.view.state === 'none'
        ? 'pending'
        : dueDate === null && paper.view.state === 'pending' ? 'none' : paper.view.state;
      const reminderNote = noteInput === undefined ? paper.view.reminderNote ?? null : noteInput.trim() || null;
      const sha = paper.view.sha256;
      const docKind = paper.suggestion.docKind;
      const autoRecordAllowed = docKind !== 'id' && docKind !== 'letter';
      const readingFinished = paper.view.ocrState !== 'queued' && paper.view.ocrState !== 'running';
      const previousMoney = moneyRecords.get(sha);
      const beforeMoney = previousMoney ? cloneRecord(previousMoney) : undefined;
      let writtenMoney = previousMoney ? cloneRecord(previousMoney) : undefined;
      const words = paperWords(paper, store, item);
      const rawReading = readingForSha(sha);
      const reading = readingWithChoices(rawReading, docKind, store, true, words);
      if (!writtenMoney && readingFinished && autoRecordAllowed) {
        writtenMoney = reading ? recordFromReading(reading, docKind) : newMoneyRecord(docKind);
      }
      if (preparedMoney.hasMoney) {
        if (!writtenMoney) writtenMoney = newMoneyRecord(docKind);
        const error = applyMoneyEdits(writtenMoney, preparedMoney);
        if (error) return failure(error.error.code, error.error.message);
      }
      const directionEdit = preparedMoney.direction === 'in' || preparedMoney.direction === 'out'
        ? preparedMoney.direction
        : null;
      const directionRemembered = directionEdit !== null
        && remembersDirectionAnswer(docKind, words, store, rawReading);
      const answerAt = (preparedMoney.currency !== undefined && writtenMoney
        && writtenMoney.source === 'typed' && writtenMoney.currency !== null)
        || directionRemembered
        ? ++typedClock
        : null;
      if (preparedMoney.currency !== undefined && writtenMoney
        && writtenMoney.source === 'typed' && writtenMoney.currency !== null && answerAt !== null) {
        writtenMoney.typedAt = answerAt;
      }
      if (directionRemembered && directionEdit && answerAt !== null && writtenMoney) {
        writtenMoney.directionAnswer = directionEdit;
        writtenMoney.directionAt = answerAt;
      }
      const afterMoney = writtenMoney ? cloneRecord(writtenMoney) : undefined;
      if (writtenMoney) moneyRecords.set(sha, writtenMoney);
      filedMoneyUndo.set(id, { before: beforeMoney, after: afterMoney });
      const current: FileView = {
        ...paper.view, shelf, year, date, store, item, dueDate, state, reminderNote, filename,
        path: `${shelf}/${year}/${filename}`,
      };
      core.filed.push({ id, edits });
      inbox = inbox.filter((f) => f.id !== id);
      shown.delete(id);
      moved.set(id, {
        view: paper.view, shelf, title: summary.lastFiledTitle,
        filename, date, year, store, item, current,
      });
      filedUndo.delete(id);
      exhaustedUndo.delete(id);
      summary.count += 1;
      summary.lastFiledTitle = filename;
      for (const other of papers.values()) {
        if (other.view.sha256 !== paper.view.sha256) continue;
        const reminder: SuggestionView['reminder'] = dueDate === null
          ? null
          : {
              date: dueDate,
              kind: other.suggestion.reminder?.kind
                ?? (other.suggestion.docKind === 'warranty' || other.suggestion.docKind === 'bill' || other.suggestion.docKind === 'id'
                  ? other.suggestion.docKind
                  : 'other'),
              source: other.suggestion.reminder?.source ?? 'explicitDate',
              isPast: other.suggestion.reminder?.isPast ?? false,
            };
        const next: SuggestionView = { ...other.suggestion, date, store, item, reminder };
        next.filename = buildPaper(other.view, next, { date, store: store ?? '', item: item ?? '' }, true).filename;
        other.suggestion = next;
      }
      return { file: current, from: paper.view.path };
    },
    move_file: (a) => {
      const id = a.id as number;
      if (qrRegistry.byId(id)) return failure('notPaper', 'This is a QR code picture. Use QR codes to change its name or kind.');
      const shelf = canonicalShelf(a.shelf);
      if (!shelf) return failure('invalidShelf');
      const dateArg = typeof a.date === 'string' && a.date.trim() ? a.date.trim() : null;
      if (dateArg && !isValidDate(dateArg)) return failure('invalidDate');
      if (binned.has(id)) return failure('notFound');
      const entry = ensureFiled(id);
      if (!entry) return failure('notFiled');
      if (paperFor(id)?.gone) return failure('fileMissing');
      const date = dateArg ?? entry.date;
      const year = Number(date.slice(0, 4));
      if (shelf === entry.shelf && year === entry.year && date === entry.date) {
        return { file: entry.current, from: entry.current.path };
      }
      const snapshot = snapshotFiled(id);
      const from = entry.current.path;
      const oldShelf = entry.shelf;
      const oldFilename = entry.filename;
      const oldYear = entry.year;
      const dateChanged = dateArg !== null && date !== entry.date;
      let baseFilename = oldFilename;
      if (dateChanged && oldFilename.startsWith(`${entry.date}_`)) {
        baseFilename = `${date}_${oldFilename.slice(entry.date.length + 1)}`;
      }
      const filename = uniqueName(shelf, year, baseFilename, id);
      if (oldShelf !== shelf) {
        const oldSummary = shelves.find((s) => s.shelf === oldShelf)!;
        oldSummary.count = Math.max(0, oldSummary.count - 1);
        if (oldSummary.lastFiledTitle === oldFilename) oldSummary.lastFiledTitle = null;
        const newSummary = shelves.find((s) => s.shelf === shelf)!;
        newSummary.count += 1;
        newSummary.lastFiledTitle = filename;
      } else if (oldFilename !== filename && oldYear === year) {
        const summary = shelves.find((s) => s.shelf === shelf)!;
        if (summary.lastFiledTitle === oldFilename) summary.lastFiledTitle = filename;
      }
      entry.shelf = shelf;
      entry.year = year;
      entry.date = date;
      entry.filename = filename;
      entry.current = {
        ...entry.current, shelf, year, date, filename, path: `${shelf}/${year}/${filename}`,
      };
      const currentMoney = moneyRecords.get(entry.current.sha256);
      filedMoneyUndo.set(id, {
        before: currentMoney ? cloneRecord(currentMoney) : undefined,
        after: currentMoney ? cloneRecord(currentMoney) : undefined,
      });
      filedUndo.set(id, snapshot);
      exhaustedUndo.delete(id);
      return { file: entry.current, from };
    },
    rename_file: (a) => {
      const id = a.id as number;
      if (qrRegistry.byId(id)) return failure('notPaper', 'This is a QR code picture. Use QR codes to change its name or kind.');
      const raw = String(a.name ?? '').trim();
      if (!raw) return failure('invalidName');
      if (binned.has(id)) return failure('notFound');
      const entry = ensureFiled(id);
      if (!entry) return failure('notFiled');
      if (paperFor(id)?.gone) return failure('fileMissing');
      const filenameInput = normalizeRequestedFilename(raw, entry.current.ext);
      if (filenameInput === entry.filename) {
        return { file: entry.current, from: entry.current.path };
      }
      const snapshot = snapshotFiled(id);
      const from = entry.current.path;
      const oldFilename = entry.filename;
      const filename = uniqueName(entry.shelf, entry.year, filenameInput, id);
      const summary = shelves.find((s) => s.shelf === entry.shelf)!;
      if (summary.lastFiledTitle === oldFilename) summary.lastFiledTitle = filename;
      entry.filename = filename;
      entry.current = {
        ...entry.current, filename, path: `${entry.shelf}/${entry.year}/${filename}`,
      };
      const currentMoney = moneyRecords.get(entry.current.sha256);
      filedMoneyUndo.set(id, {
        before: currentMoney ? cloneRecord(currentMoney) : undefined,
        after: currentMoney ? cloneRecord(currentMoney) : undefined,
      });
      filedUndo.set(id, snapshot);
      exhaustedUndo.delete(id);
      return { file: entry.current, from };
    },
    rotate_file: (a) => {
      const id = a.id as number;
      if (binned.has(id)) return failure('notFound');
      const view = resolveView(id);
      if (!view) return failure('notFound');
      if (paperFor(id)?.gone) return failure('fileMissing');
      const step = a.clockwise ? 90 : 270;
      const rotatedDeg = ((view.rotatedDeg || 0) + step) % 360;
      // Like the Rust core, a turn saves the turn and asks for the page to be read again,
      // except where reading is impossible (locked PDFs and unsupported types).
      const reread = view.ocrState !== 'needsPassword' && view.ocrState !== 'unsupported';
      setLiveView(id, reread ? { ...view, rotatedDeg, ocrState: 'queued', ocrDetail: null } : { ...view, rotatedDeg });
      if (reread) scheduleReading(id);
      return resolveView(id)!;
    },
    read_again: (a) => {
      const id = a.id as number;
      if (binned.has(id)) return failure('notFound');
      const view = resolveView(id);
      if (!view) return failure('notFound');
      if (view.ocrState === 'needsPassword') return failure('needsPassword');
      if (view.ocrState === 'unsupported') return failure('unsupported');
      if (view.ocrState === 'queued' || view.ocrState === 'running') return view;
      setLiveView(id, { ...view, ocrState: 'queued', ocrDetail: null });
      scheduleReading(id);
      return resolveView(id)!;
    },
    removal_check: (a) => {
      const id = a.id as number;
      const gone = paperFor(id)?.gone;
      const view = binned.has(id) || gone ? undefined : asKept(id);
      if (!view) return failure(gone ? 'fileMissing' : 'notFound');
      return {
        name: view.filename,
        onlyCopy: !!scenario.onlyCopy?.includes(id),
        otherCopies: sameAs(view),
        reading: view.ocrState === 'queued' || view.ocrState === 'running',
        canTrash: !scenario.noTrash,
      };
    },
    remove_file: (a) => {
      const id = a.id as number;
      const gone = paperFor(id)?.gone;
      const view = binned.has(id) || gone ? undefined : asKept(id);
      if (!view) return failure(gone ? 'fileMissing' : 'notFound');
      if (scenario.noTrash) return failure('noTrash');
      const waiting = inbox.some((f) => f.id === id);
      const entry = waiting ? undefined : ensureFiled(id);
      const summary = entry && shelves.find((s) => s.shelf === entry.shelf)!;
      const removedMoney = moneyRecords.get(view.sha256);
      if (removedMoney) moneyRecords.delete(view.sha256);
      binned.set(id, {
        view, entry, waiting, title: summary?.lastFiledTitle ?? null,
        reading: view.ocrState === 'queued' || view.ocrState === 'running',
        money: removedMoney ? cloneRecord(removedMoney) : undefined,
      });
      if (summary) {
        summary.count -= 1;
        if (summary.lastFiledTitle === entry.filename) summary.lastFiledTitle = null;
      }
      inbox = inbox.filter((f) => f.id !== id);
      moved.delete(id);
      // Removing a paper ends any filing Undo it had.
      filedUndo.delete(id);
      filedMoneyUndo.delete(id);
      exhaustedUndo.delete(id);
      return { file: view };
    },
    restore_removed: (a) => {
      const id = a.id as number;
      const kept = binned.get(id);
      if (!kept) return failure('undoUnavailable');
      binned.delete(id);
      if (kept.money && !moneyRecords.has(kept.view.sha256)) {
        moneyRecords.set(kept.view.sha256, cloneRecord(kept.money));
      }
      let restoredName: 'original' | 'changed' = 'original';
      let restoredView = kept.view;
      if (kept.entry) {
        const entry = cloneMoved(kept.entry);
        const used = taken.has(`${entry.shelf}/${entry.year}/${collisionKey(entry.filename)}`)
          || [...moved.entries()].some(([otherId, other]) => otherId !== id && other.shelf === entry.shelf
            && other.year === entry.year && collisionKey(other.filename) === collisionKey(entry.filename));
        if (used) {
          const filename = uniqueName(entry.shelf, entry.year, entry.filename, id);
          if (filename !== entry.filename) restoredName = 'changed';
          entry.filename = filename;
          entry.current = { ...entry.current, filename, path: `${entry.shelf}/${entry.year}/${filename}` };
        }
        if (kept.reading) {
          entry.current = { ...entry.current, ocrState: 'queued', ocrDetail: null };
          scheduleReading(id);
        }
        moved.set(id, entry);
        const summary = shelves.find((s) => s.shelf === entry.shelf)!;
        summary.count += 1;
        summary.lastFiledTitle = kept.title;
        restoredView = entry.current;
      }
      if (kept.waiting) {
        const used = inbox.some((file) => file.id !== id && collisionKey(file.filename) === collisionKey(kept.view.filename));
        if (used) {
          const filename = numberedComponent(kept.view.filename, 2);
          restoredView = { ...kept.view, filename, path: `Inbox/${filename}` };
          if (filename !== kept.view.filename) restoredName = 'changed';
        }
        inbox = [...inbox, restoredView].sort((x, y) => x.id - y.id);
        const paper = papers.get(id);
        if (paper) paper.view = restoredView;
        if (kept.reading) {
          setLiveView(id, { ...restoredView, ocrState: 'queued', ocrDetail: null });
          restoredView = resolveView(id)!;
          scheduleReading(id);
        }
      }
      return { file: restoredView, restoredName };
    },
    show_in_folder: (a) => {
      const id = a.id as number;
      if (binned.has(id)) return failure('notFound');
      if (paperFor(id)?.gone) return failure('fileMissing');
      if (!resolveView(id)) return failure('notFound');
      return null;
    },
    undo_filing: (a) => {
      const id = a.id as number;
      const qrFile = qrRegistry.undo(id);
      if (qrFile) {
        filedUndo.delete(id);
        filedMoneyUndo.delete(id);
        return { file: qrFile, restoredName: 'original' };
      }
      if (binned.has(id)) return failure('undoUnavailable');
      if (paperFor(id)?.gone) return failure('undoUnavailable');
      const currentNow = moved.get(id)?.current;
      const shaBefore = currentNow?.sha256
        ?? papers.get(id)?.view.sha256
        ?? findDrawn(id)?.view.sha256;
      const restoreMoney = () => {
        const saved = filedMoneyUndo.get(id);
        filedMoneyUndo.delete(id);
        if (!saved || !shaBefore) return;
        const currentMoney = moneyRecords.get(shaBefore);
        if (currentMoney && saved.after && JSON.stringify(currentMoney) === JSON.stringify(saved.after)) {
          if (saved.before) moneyRecords.set(shaBefore, cloneRecord(saved.before));
          else moneyRecords.delete(shaBefore);
        }
      };
      const snapshot = filedUndo.get(id);
      if (snapshot) {
        filedUndo.delete(id);
        shelves.forEach((summary, index) => Object.assign(summary, snapshot.shelves[index]!));
        const restored = cloneMoved(snapshot.entry);
        // A page turn or reading made after the move or rename stays as it is now.
        if (currentNow) {
          restored.current = {
            ...restored.current,
            rotatedDeg: currentNow.rotatedDeg,
            ocrState: currentNow.ocrState,
            ocrEngine: currentNow.ocrEngine,
            ocrDetail: currentNow.ocrDetail,
          };
        }
        const used = taken.has(`${restored.shelf}/${restored.year}/${collisionKey(restored.filename)}`)
          || [...moved.entries()].some(([otherId, other]) => otherId !== id && other.shelf === restored.shelf
            && other.year === restored.year && collisionKey(other.filename) === collisionKey(restored.filename));
        let restoredName: 'original' | 'changed' = 'original';
        if (used) {
          const filename = uniqueName(restored.shelf, restored.year, restored.filename, id);
          if (filename !== restored.filename) restoredName = 'changed';
          restored.filename = filename;
          restored.current = { ...restored.current, filename, path: `${restored.shelf}/${restored.year}/${filename}` };
        }
        moved.set(id, restored);
        exhaustedUndo.add(id);
        restoreMoney();
        return { file: restored.current, restoredName };
      }
      if (exhaustedUndo.has(id)) return failure('undoUnavailable');
      const before = moved.get(id);
      if (!before) return failure('undoUnavailable');
      moved.delete(id);
      const summary = shelves.find((s) => s.shelf === before.shelf)!;
      summary.count -= 1;
      summary.lastFiledTitle = before.title;
      const baseName = scenario.nameTaken
        ? numberedComponent(before.view.filename, 2)
        : before.view.filename;
      const view = {
        ...before.view,
        filename: baseName,
        path: `Inbox/${baseName}`,
        rotatedDeg: currentNow?.rotatedDeg ?? before.view.rotatedDeg,
        ocrState: currentNow?.ocrState ?? before.view.ocrState,
        ocrDetail: currentNow?.ocrDetail ?? before.view.ocrDetail,
        ocrEngine: currentNow?.ocrEngine ?? before.view.ocrEngine,
      };
      const paper = papers.get(id);
      if (paper) {
        paper.view = view;
        if (view.ocrState === 'queued') scheduleReading(id);
      }
      inbox = [...inbox, view].sort((x, y) => x.id - y.id);
      restoreMoney();
      return { file: view, restoredName: scenario.nameTaken ? 'changed' : 'original' };
    },
    recent_filings: (a) => {
      const limit = Math.max(0, Math.min(20, Number(a.limit)));
      if (scenario.recent) return scenario.recent.slice(0, limit);
      return [...moved.keys()]
        .reverse()
        .slice(0, limit)
        .map((id) => moved.get(id)!.current);
    },
    open_link: () => null,
    ...qrHandlers,
    qr_keep: (a) => {
      const id = a.id as number;
      if (qrRegistry.byId(id)) return failure('alreadyKept', 'This picture is already in QR codes.');
      const view = inbox.find((file) => file.id === id);
      const paper = papers.get(id);
      if (!view || !paper) return failure('notInInbox', 'Only a picture waiting on your desk can go to QR codes. A filed paper stays filed.');
      const ext = view.ext.toLowerCase();
      if (!IMAGE_EXT.has(ext)) return failure('notPicture', 'Only pictures can go to QR codes.');
      const previousPaper = structuredClone(paper);
      const previousView = { ...view };
      const label = paper.suggestion.store ?? paper.suggestion.item ?? null;
      const record = {
        version: 1,
        sha256: view.sha256,
        last_known_rel_path: `QR Codes/Unknown/${view.filename}`,
        kind: 'other' as const,
        person_label: label,
        app_label: null,
        masked_details: [],
        marks: { fixed_amount: null, looks_single_use: false, expiry: null },
        contains_sign_in_code: false,
      };
      const found = qrRegistry.add(
        {
          record,
          codes: [{ box: { x: 0, y: 0, width: 1, height: 1 }, kind: 'other', person_label: label, app_label: null, masked_details: [], marks: record.marks, link: null }],
        },
        id,
      );
      papers.delete(id);
      inbox = inbox.filter((file) => file.id !== id);
      moved.delete(id);
      qrRegistry.clearUndo(id);
      qrRegistry.setUndo(id, () => {
        qrRegistry.removeById(id);
        papers.set(id, previousPaper);
        inbox = [...inbox.filter((file) => file.id !== id), previousView].sort((left, right) => left.id - right.id);
        return previousView;
      });
      return qrRegistry.viewOf(found);
    },
    qr_not_code: (a) => {
      const id = a.id as number;
      const found = qrRegistry.byId(id);
      if (!found) return failure('notInQrCodes', 'This picture isn’t filed under QR codes.');
      const previous = structuredClone(found);
      const view = qrRegistry.viewOf(found);
      const name = view.filename;
      const inboxView: FileView = {
        ...view,
        path: `Inbox/${name}`,
        filename: name,
        shelf: null,
        year: null,
      };
      const base = fake(id, 'photo');
      const restoredPaper: FakePaper = {
        ...base,
        art: 'photo',
        view: inboxView,
        suggestion: { ...base.suggestion, filename: name, shelf: null },
      };
      qrRegistry.removeById(id);
      papers.set(id, restoredPaper);
      inbox = [...inbox.filter((file) => file.id !== id), inboxView].sort((left, right) => left.id - right.id);
      qrRegistry.setUndo(id, () => {
        papers.delete(id);
        inbox = inbox.filter((file) => file.id !== id);
        const restored = qrRegistry.add(previous, id);
        return qrRegistry.viewOf(restored);
      });
      return inboxView;
    },
    undo_import: (a) => {
      const ids = a.ids as number[];
      const removed: number[] = [];
      const stayed: number[] = [];
      for (const id of ids) {
        let done = false;
        if (qrRegistry.byId(id)) {
          qrRegistry.removeById(id);
          done = true;
        }
        if (inbox.some((file) => file.id === id)) {
          inbox = inbox.filter((file) => file.id !== id);
          papers.delete(id);
          moved.delete(id);
          binned.delete(id);
          done = true;
        } else if (moved.delete(id)) {
          done = true;
        }
        if (done) removed.push(id);
        else stayed.push(id);
      }
      return { removed, stayed, message: stayed.length ? 'Some files could not be taken back.' : null };
    },
    import_paths: (a) => {
      if (scenario.dropped) return scenario.dropped;
      const paths = a.paths as string[];
      const nextPaper = (path: string): ImportedFile => {
        let id = 900;
        while (papers.has(id)) id += 1;
        const paper = fake(id, 'receipt');
        core.add(paper);
        return {
          sourceName: path.split(/[\\/]/).pop()!, status: 'imported', path: paper.view.path, duplicateOf: null,
          id: paper.view.id, code: null, message: null,
        };
      };
      const delay = scenario.importDelayMs ?? 0;
      if (delay <= 0) return paths.map(nextPaper);
      return new Promise<ImportedFile[]>((resolve) => {
        const total = paths.length;
        let done = 0;
        let lastEmit = performance.now();
        const results: ImportedFile[] = [];
        const tell = (force: boolean) => {
          const now = performance.now();
          if (!force && now - lastEmit < 100) return;
          lastEmit = now;
          void emit('import-progress', { done, total }).catch(() => undefined);
        };
        tell(true);
        const step = () => {
          if (done >= total) {
            tell(true);
            resolve(results);
            return;
          }
          results.push(nextPaper(paths[done]!));
          done += 1;
          tell(done === total);
          if (done === total) {
            resolve(results);
            return;
          }
          setTimeout(step, delay);
        };
        if (total === 0) {
          resolve(results);
          return;
        }
        setTimeout(step, delay);
      });
    },
    get_page_image: (a) => {
      const id = a.id as number;
      if (binned.has(id)) return failure('notFound');
      const qr = qrRegistry.byId(id);
      if (qr) return drawQr(qr, a.maxPx as number);
      const view = resolveView(id);
      if (!view) return failure('notFound');
      const paper = paperFor(a.id as number)!;
      if (paper.gone) return failure('fileMissing');
      if (view.ocrState === 'needsPassword') return failure('needsPassword');
      return scenario.pageImage ? scenario.pageImage({ ...paper, view }, a.maxPx as number) : failure('unreadable');
    },
    get_page_count: (a) => {
      const id = a.id as number;
      if (binned.has(id)) return failure('notFound');
      if (paperFor(id)?.gone) return failure('fileMissing');
      if (!resolveView(id)) return failure('notFound');
      return scenario.pageCount ?? 1;
    },
    search: (a) => {
      const raw = (a.query as string).trim();
      const narrowFrom = typeof a.from === 'string' && a.from ? a.from : null;
      const narrowTo = typeof a.to === 'string' && a.to ? a.to : null;
      const typedArg = a.typedDate as { from?: unknown; to?: unknown } | undefined;
      const typedFrom = typeof typedArg?.from === 'string' && typedArg.from ? typedArg.from : null;
      const typedTo = typeof typedArg?.to === 'string' && typedArg.to ? typedArg.to : null;
      const typedActive = typedFrom !== null || typedTo !== null;
      const range = narrowFrom !== null || narrowTo !== null;
      if (!raw && !range && !typedActive) return [];
      const allPapers = new Map<number, FakePaper>();
      for (const paper of papers.values()) allPapers.set(paper.view.id, paper);
      // The papers that only fill a drawer are scenery: they join once something is done to them.
      for (const [id, entry] of moved) {
        if (!allPapers.has(id)) allPapers.set(id, { art: 'photo', view: entry.view, suggestion: fake(id, 'photo').suggestion });
      }
      const paperDocs = [...allPapers.values()].filter((p) => !binned.has(p.view.id)).map((p) => {
        const view = moved.get(p.view.id)?.current ?? p.view;
        const filed = moved.get(p.view.id)?.shelf ?? view.shelf ?? null;
        const record = textState.get(p.view.id) ?? view.ocrState;
        return {
          p, view, filed, name: view.filename,
          // A paper not read yet, or one that could not be read, can match on its name only.
          // Old words stay searchable while a re-reading is queued or running.
          body: ['done', 'partial', 'noText'].includes(record) ? textOf(p.view.id) : '',
          date: view.date ?? null,
        };
      });
      const KIND_WORD: Record<string, string> = { payment: 'Payment', wifi: 'Wi-Fi', link: 'Link', contact: 'Contact', ticket_or_pass: 'Ticket or pass', event: 'Event', sign_in_code: 'Login code', other: 'Unknown' };
      const qrDocs = qrRegistry.list().map((record) => {
        const code = qrRegistry.bySha(record.sha256)!;
        const view = qrRegistry.viewOf(code);
        return {
          p: { art: 'photo' as const, view, suggestion: fake(view.id, 'photo').suggestion },
          view,
          filed: null,
          name: view.filename,
          body: [record.person_label, record.app_label, KIND_WORD[record.kind], ...record.masked_details].filter(Boolean).join(' '),
          date: null,
        };
      });
      const docs = [...paperDocs, ...qrDocs];
      const inRange = (date: string | null, from: string | null, to: string | null) =>
        (!from || (!!date && date >= from)) && (!to || (!!date && date <= to));
      const narrowOk = (date: string | null) => inRange(date, narrowFrom, narrowTo);
      const typedOk = (date: string | null) => typedActive && inRange(date, typedFrom, typedTo);
      const readingState = (ocr: OcrState) =>
        ocr === 'queued' || ocr === 'waiting' ? 'waiting'
          : ocr === 'running' ? 'reading'
            : ocr === 'done' || ocr === 'partial' || ocr === 'noText' ? 'done'
              : 'couldNotRead';
      const resultOf = (
        doc: typeof docs[number],
        nameMatch: boolean,
        textMatch: boolean,
        snippet: string,
      ) => ({
        id: doc.p.view.id, path: doc.view.path, filename: doc.name, shelf: doc.filed,
        year: doc.filed ? doc.view.year ?? Number(doc.date!.slice(0, 4)) : null,
        date: doc.date, snippet,
        matchedIn: nameMatch ? (textMatch ? 'nameAndText' : 'name') : 'text', nameMatch,
        readingState: readingState(doc.view.ocrState), missing: doc.view.bytes <= 0,
      });
      const highlightSubstring = (text: string, needle: string) => {
        const at = text.toLowerCase().indexOf(needle.toLowerCase());
        if (at < 0) return escapeHtml(text);
        return `${escapeHtml(text.slice(0, at))}<mark>${escapeHtml(text.slice(at, at + needle.length))}</mark>${escapeHtml(text.slice(at + needle.length))}`;
      };
      const terms = raw.split(/\s+/).map(tokensOf).filter((term) => term.length > 0);
      const fallback = raw.length <= 2 || terms.length === 0;
      const shortTwo = [...raw].length === 2 && /^\p{L}{2}$/u.test(raw);
      const page = (
        hits: unknown[],
        correction: { typed: string; used: string } | null,
        groups: { dated: number; names: number; words: number },
      ) => {
        const limitValue = a.limit === undefined ? 30 : Number(a.limit);
        const limit = Number.isFinite(limitValue) ? Math.max(0, Math.min(1000, Math.trunc(limitValue))) : 30;
        const offsetValue = Number(a.offset ?? 0);
        const offset = Number.isFinite(offsetValue) ? Math.max(0, Math.trunc(offsetValue)) : 0;
        return { total: hits.length, groups, results: hits.slice(offset, offset + limit), correction };
      };
      const datedDocs = typedActive
        ? docs
          .filter((doc) => narrowOk(doc.date) && typedOk(doc.date))
          .sort((left, right) => (right.date ?? '').localeCompare(left.date ?? '') || left.view.path.localeCompare(right.view.path))
        : [];
      if (!raw) {
        if (!datedDocs.length && !range) return [];
        const hits = datedDocs.map((doc) => resultOf(doc, false, false, ''));
        const groups = range || typedActive
          ? { dated: hits.length, names: 0, words: 0 }
          : { dated: 0, names: 0, words: 0 };
        return page(hits, null, groups);
      }
      if (fallback) {
        const foldedRaw = fold(raw);
        const nameHits = docs
          .filter((doc) => narrowOk(doc.date) && doc.name.toLowerCase().includes(raw.toLowerCase()))
          .map((doc) => ({ doc, result: resultOf(doc, true, false, highlightSubstring(doc.name, raw)) }));
        if (!shortTwo) {
          const hits = nameHits.map(({ result }) => result);
          return page(hits, null, { dated: 0, names: hits.length, words: 0 });
        }
        const named = new Set(nameHits.map(({ doc }) => doc.p.view.id));
        const pageHits = docs
          .filter((doc) => narrowOk(doc.date) && !named.has(doc.p.view.id)
            && tokensOf(doc.body).some((token) => token === foldedRaw))
          .map((doc) => resultOf(doc, false, true, snippetFor(doc.body, [[foldedRaw]], false)));
        const hits = [...nameHits.map(({ result }) => result), ...pageHits];
        return page(hits, null, { dated: 0, names: nameHits.length, words: pageHits.length });
      }
      const findLiteral = (queryTerms: string[][], withDated: boolean) => {
        const dated = withDated ? datedDocs : [];
        const datedIds = new Set(dated.map((doc) => doc.p.view.id));
        const nameExact: unknown[] = [];
        const namePrefixOnly: unknown[] = [];
        const pageExact: unknown[] = [];
        const pagePrefixOnly: unknown[] = [];
        const matched = docs
          .filter((doc) => narrowOk(doc.date) && !datedIds.has(doc.p.view.id))
          .flatMap((doc) => {
            const nameTokens = tokensOf(doc.name);
            const bodyTokens = tokensOf(doc.body);
            const nameExact = matchesTerms(nameTokens, queryTerms, false);
            const namePrefix = nameExact || matchesTerms(nameTokens, queryTerms, true);
            const bodyExact = matchesTerms(bodyTokens, queryTerms, false);
            const bodyPrefix = bodyExact || matchesTerms(bodyTokens, queryTerms, true);
            if (!namePrefix && !bodyPrefix) return [];
            const textMatch = bodyPrefix;
            const snippet = bodyPrefix ? snippetFor(doc.body, queryTerms, !bodyExact) : '';
            const result = resultOf(doc, namePrefix, textMatch, snippet);
            if (namePrefix) {
              return [{ category: nameExact ? 'nameExact' : 'namePrefix', result }];
            }
            return [{ category: bodyExact ? 'pageExact' : 'pagePrefix', result }];
          });
        for (const entry of matched) {
          if (entry.category === 'nameExact') nameExact.push(entry.result);
          else if (entry.category === 'namePrefix') namePrefixOnly.push(entry.result);
          else if (entry.category === 'pageExact') pageExact.push(entry.result);
          else pagePrefixOnly.push(entry.result);
        }
        const byPath = (left: unknown, right: unknown) =>
          String((left as { path: string }).path).localeCompare(String((right as { path: string }).path));
        nameExact.sort(byPath);
        namePrefixOnly.sort(byPath);
        pageExact.sort(byPath);
        pagePrefixOnly.sort(byPath);
        const hits = [
          ...dated.map((doc) => resultOf(doc, false, false, '')),
          ...nameExact,
          ...namePrefixOnly,
          ...pageExact,
          ...pagePrefixOnly,
        ];
        return {
          hits,
          groups: {
            dated: dated.length,
            names: nameExact.length + namePrefixOnly.length,
            words: pageExact.length + pagePrefixOnly.length,
          },
        };
      };
      const literal = findLiteral(terms, true);
      if (literal.hits.length > 0) return page(literal.hits, null, literal.groups);

      const DATE_WORDS = new Set([
        'january', 'february', 'march', 'april', 'may', 'june', 'july', 'august', 'september', 'october', 'november', 'december',
        'jan', 'feb', 'mar', 'apr', 'jun', 'jul', 'aug', 'sep', 'sept', 'oct', 'nov', 'dec',
        'monday', 'tuesday', 'wednesday', 'thursday', 'friday', 'saturday', 'sunday',
        'today', 'tomorrow', 'yesterday',
      ]);
      const words = raw.split(/\s+/).filter(Boolean);
      const canGuess = (word: string) => {
        const chars = [...word];
        if (chars.length < 4 || chars.length > 64 || !/^\p{L}+$/u.test(word)) return false;
        return !DATE_WORDS.has(fold(word));
      };
      if (!words.some(canGuess)) return page([], null, literal.groups);
      const documentCounts = new Map<string, number>();
      for (const doc of docs) {
        const seen = new Set([...tokensOf(doc.name), ...tokensOf(doc.body)]);
        for (const token of seen) {
          if ([...token].length < 4 || !/^\p{L}+$/u.test(token)) continue;
          documentCounts.set(token, (documentCounts.get(token) ?? 0) + 1);
        }
      }
      const distance = (left: string[], right: string[], max: number): number | null => {
        if (Math.abs(left.length - right.length) > max) return null;
        let previous = Array.from({ length: right.length + 1 }, (_, index) => index);
        for (let i = 0; i < left.length; i += 1) {
          const current = [i + 1];
          for (let j = 0; j < right.length; j += 1) {
            const cost = left[i] === right[j] ? 0 : 1;
            current.push(Math.min(previous[j]! + cost, previous[j + 1]! + 1, current[j]! + 1));
          }
          previous = current;
        }
        const found = previous[right.length]!;
        return found > 0 && found <= max ? found : null;
      };
      const closeWord = (word: string) => {
        if (!canGuess(word)) return null;
        const chars = [...fold(word)];
        if ([...documentCounts.keys()].some((known) => known.startsWith(chars.join('')))) return null;
        const max = chars.length <= 7 ? 1 : 2;
        let best: { word: string; distance: number; docs: number } | null = null;
        for (const [candidate, count] of documentCounts) {
          const candidateChars = [...candidate];
          if (Math.abs(candidateChars.length - chars.length) > max) continue;
          const found = distance(chars, candidateChars, max);
          if (found === null) continue;
          if (!best || found < best.distance
            || (found === best.distance && (count > best.docs || (count === best.docs && candidate < best.word)))) {
            best = { word: candidate, distance: found, docs: count };
          }
        }
        return best?.word ?? null;
      };
      const corrected = words.map((word) => closeWord(word) ?? word);
      if (corrected.every((word, index) => word === words[index])) return page([], null, literal.groups);
      const correctedHits = findLiteral(corrected.map(tokensOf), false);
      if (correctedHits.hits.length === 0) return page([], null, literal.groups);
      return page(correctedHits.hits, { typed: raw, used: corrected.join(' ') }, correctedHits.groups);
    },
    get_file: (a) => {
      const id = a.id as number;
      if (binned.has(id)) return failure('notFound');
      const qr = qrRegistry.byId(id);
      if (qr) return qrRegistry.viewOf(qr);
      const view = asKept(id);
      if (!view) return failure('notFound');
      return view;
    },
    list_shelf: (a) => {
      const shelf = a.shelf as string;
      if (!(SHELVES as readonly string[]).includes(shelf)) return failure('invalidShelf');
      const now = [...moved.values()].filter((m) => m.shelf === shelf).map((m) => m.current);
      // A paper in a drawer says what its reminder is.
      const due = handlers.list_reminders!({ today: new Date().toLocaleDateString('sv') }) as { sha256: string; dueDate: string; note: string | null }[];
      return [...now, ...already(shelf)]
        .sort((x, y) =>
          (y.year ?? 0) - (x.year ?? 0)
          || (y.date ?? '').localeCompare(x.date ?? '')
          || x.path.localeCompare(y.path))
        .map((file) => {
          const reminder = due.find((r) => r.sha256 === file.sha256);
          return reminder ? { ...file, dueDate: reminder.dueDate, reminderNote: reminder.note } : file;
        });
    },
    get_preview_text: (a) => {
      const id = a.id as number;
      if (binned.has(id)) return failure('notFound');
      if (paperFor(id)?.gone) return failure('fileMissing');
      const view = resolveView(id);
      if (!view) return failure('notFound');
      // The stored reading's answer stays readable until the next reading replaces it.
      const recorded = textState.get(id);
      const state = recorded ?? view.ocrState;
      const text = (state === 'done' || state === 'partial') ? textOf(id) : '';
      const detail = state === 'failed' || state === 'needsPassword' || state === 'unsupported' || state === 'waiting'
        ? view.ocrDetail : null;
      return { id, state, text, engine: 'fake', detail };
    },
    'plugin:path|resolve_directory': () => documents,
    'plugin:path|join': (a) => joinPath(a.paths as string[]),
    'plugin:dialog|open': () => scenario.picked ?? null,
  };

  const needsSession = new Set([
    'list_inbox', 'get_file', 'suggest_file', 'describe_files', 'file_file', 'move_file', 'rename_file',
    'rotate_file', 'read_again', 'show_in_folder', 'undo_filing', 'undo_import', 'removal_check', 'remove_file',
    'restore_removed', 'get_preview_text', 'get_page_image', 'get_page_count', 'list_pdfs', 'get_pdf_paper_states', 'open_pdf', 'get_pdf_page_image',
    'save_pdfs', 'place_pdf_save', 'undo_pdf_save', 'shelf_summary',
    'list_shelf', 'recent_filings', 'search', 'money_get', 'money_set', 'money_undo',
    'money_book', 'money_decide_double', 'money_save_csv', 'money_print',
    'qr_list', 'qr_open', 'qr_image', 'qr_open_link', 'qr_set_labels', 'qr_keep', 'qr_not_code',
    'snap_start', 'snap_report', 'snap_stop',
  ]);

  // The Money page: filed papers with amounts, and the two answers it can give.
  const money = scenario.money ?? moneyDemo([]);
  for (const paper of money.papers) papers.set(paper.view.id, paper);
  const amounts = structuredClone(money.data);

  // The 0.4 Money page's commands, as `commands/money_book.rs` answers them.
  const pageKind = (kind: string): BookPaper['docKind'] =>
    kind === 'receipt' || kind === 'bill' ? kind : 'unknown';
  const given = (): BookPaper[] => scenario.book?.papers ?? amounts.papers.map((p) => ({
    ...p, docKind: pageKind(p.docKind), drawer: paperFor(p.id)?.view.shelf ?? null,
  }));
  for (const p of scenario.book?.papers ?? []) {
    const paper = fake(p.id, p.docKind === 'bill' ? 'bill' : 'receipt', { store: p.store ?? undefined, item: p.item ?? undefined, date: p.date ?? '2026-12-01' });
    paper.view = { ...paper.view, shelf: p.drawer, date: p.date, store: p.store, item: p.item, state: 'filed', path: `filed/${p.id}.${paper.view.ext}` };
    papers.set(p.id, paper);
  }
  /** A made-up paper's saved record, before anything is typed over it. */
  const givenRecord = (id: number): FakeMoneyRecord | null => {
    const p = given().find((row) => row.id === id);
    return p ? {
      ...newMoneyRecord(p.docKind === 'unknown' ? 'unknown' : p.docKind), totalMinor: p.totalMinor, currency: p.currency,
      places: p.places ?? (p.currency ? placesOf(p.currency) : 2), direction: p.moneyDirection, amountNeedsCheck: p.amountNeedsCheck,
    } : null;
  };
  const answers = new Map<string, 'same' | 'different'>();
  const answerKey = (ids: number[]) => [...ids].sort((a, b) => a - b).join();
  const bookNow = (): Book => {
    const unusable = scenario.book?.problems ?? [];
    const rows = new Map(given().map((p) => [p.id, p]));
    // Papers filed during the visit, once they have a record.
    for (const [id, entry] of moved) {
      if (!rows.has(id) && moneyRecords.has(entry.current.sha256)) {
        rows.set(id, {
          id, date: entry.current.date, store: entry.current.store, item: entry.current.item, type: null,
          docKind: 'unknown', totalMinor: null, currency: null, moneyDirection: null, amountNeedsCheck: false,
          drawer: entry.current.shelf,
        });
      }
    }
    const list: BookPaper[] = [];
    for (const row of rows.values()) {
      if (binned.has(row.id) || unusable.some((problem) => problem.id === row.id)) continue;
      const view = moved.get(row.id)?.current ?? paperFor(row.id)?.view;
      const record = view && moneyRecords.get(view.sha256);
      const paper: BookPaper = record ? {
        ...row, totalMinor: record.totalMinor, currency: record.currency, places: record.places,
        moneyDirection: record.direction, amountNeedsCheck: record.amountNeedsCheck,
        docKind: row.docKind === 'unknown' && record.docKind !== 'other' ? record.docKind : row.docKind,
      } : { ...row, places: row.places ?? (row.currency ? placesOf(row.currency) : 2) };
      if (paper.moneyDirection !== 'notPayment') list.push(paper);
    }
    const here = new Set(list.map((p) => p.id));
    const doubles = (scenario.book?.doubles ?? amounts.doubles).flatMap((d) => {
      const ids = d.ids.filter((id) => here.has(id));
      const answer = answers.get(answerKey(d.ids)) ?? d.decision;
      if (ids.length < 2 || answer === 'different') return [];
      return [{ ...d, ids, countId: ids.includes(d.countId) ? d.countId : ids[0]!, decision: answer === 'same' ? 'same' as const : null }];
    });
    return structuredClone({ today: scenario.book?.today ?? amounts.today, papers: list, doubles, problems: unusable });
  };
  const moneyPaperFor = (id: number): FakePaper | undefined => {
    const paper = paperFor(id);
    if (paper) return paper;
    findDrawn(id);
    return drawn.get(id);
  };
  const moneyViewFor = (id: number): MoneyPaperView | { error: { code: string; message: string } } => {
    if (binned.has(id)) return { error: { code: 'notFound', message: FAILURE_MESSAGES.notFound! } };
    const paper = moneyPaperFor(id);
    if (!paper) return { error: { code: 'notFound', message: FAILURE_MESSAGES.notFound! } };
    const live = moved.get(id)?.current;
    const kind = paper.suggestion.docKind;
    const store = live?.store ?? paper.suggestion.store ?? paper.view.store ?? null;
    const filed = moved.has(id) || paper.view.shelf !== null;
    const preview = moneyPreview(
      paper.view.sha256,
      kind,
      null,
      store,
      !filed,
      paperWords(paper, store, paper.suggestion.item),
    );
    if ('error' in preview) return preview;
    return { docKind: kind, money: preview.view };
  };
  Object.assign(handlers, {
    money_book: () => bookNow(),
    money_save_csv: (a: Record<string, unknown>) =>
      scenario.cancelSave ? null : joinPath([documents, sanitizeFullComponent(a.suggestedName as string)]),
    money_print: () => null,
    money_get: (a: Record<string, unknown>) => {
      const view = moneyViewFor(a.id as number);
      if ('error' in view) return failure(view.error.code, view.error.message);
      return view;
    },
    money_set: (a: Record<string, unknown>) => {
      const id = a.id as number;
      if (binned.has(id)) return failure('notFound');
      const paper = moneyPaperFor(id);
      if (!paper) return failure('notFound');
      const preparedResult = prepareMoneyEdits({
        totalMinor: a.totalMinor as string | null | undefined,
        currency: a.currency as string | null | undefined,
        moneyDirection: a.moneyDirection as MoneyDirection | null | undefined,
      });
      if ('error' in preparedResult) {
        return failure(preparedResult.error.code, preparedResult.error.message);
      }
      const prepared = preparedResult.money;
      const live = moved.get(id)?.current;
      const view = live ?? paper.view;
      const filed = moved.has(id) || paper.view.shelf !== null;
      const sha = view.sha256;
      const existing = moneyRecords.get(sha);
      if (!existing && !filed) {
        return failure('notFiled', 'File this paper first, then change its amount.');
      }
      if (!prepared.hasMoney) {
        const unchanged = moneyViewFor(id);
        if ('error' in unchanged) return failure(unchanged.error.code, unchanged.error.message);
        return unchanged;
      }
      const kind = paper.suggestion.docKind;
      const store = live?.store ?? paper.suggestion.store ?? paper.view.store ?? null;
      const before = existing ? cloneRecord(existing) : undefined;
      const directionBefore = rememberedDirection(store);
      const directionEdit = prepared.direction === 'in' || prepared.direction === 'out'
        ? prepared.direction
        : null;
      const words = paperWords(paper, store, paper.suggestion.item);
      const reading = readingForSha(sha);
      const directionRemembered = directionEdit !== null
        && remembersDirectionAnswer(kind, words, store, reading);
      const record = existing ? cloneRecord(existing) : givenRecord(id) ?? (() => {
        const withChoices = readingWithChoices(reading, kind, store, !filed, words);
        return withChoices ? recordFromReading(withChoices, kind) : newMoneyRecord(kind);
      })();
      const error = applyMoneyEdits(record, prepared);
      if (error) return failure(error.error.code, error.error.message);
      const choseCurrency = prepared.currency !== undefined && record.currency !== null;
      const answerAt = choseCurrency || directionRemembered ? ++typedClock : null;
      if (choseCurrency && answerAt !== null) record.typedAt = answerAt;
      if (directionRemembered && directionEdit && answerAt !== null) {
        record.directionAnswer = directionEdit;
        record.directionAt = answerAt;
      }
      if (!existing || JSON.stringify(record) !== JSON.stringify(existing)) {
        moneyRecords.set(sha, record);
        moneySetUndo.set(id, { sha, previous: before, written: cloneRecord(record) });
      }
      const savedName = (store ?? '').trim();
      const directionSaved = directionRemembered && savedName
        && (directionEdit === 'in' || (directionEdit === 'out' && directionBefore === 'in'))
        ? { direction: directionEdit, name: savedName }
        : undefined;
      const savedView = moneyViewFor(id);
      if ('error' in savedView) return savedView;
      return directionSaved ? { ...savedView, directionSaved } : savedView;
    },
    money_undo: (a: Record<string, unknown>) => {
      const id = a.id as number;
      if (binned.has(id)) return failure('notFound');
      const paper = moneyPaperFor(id);
      if (!paper) return failure('notFound');
      const view = moved.get(id)?.current ?? paper.view;
      const snapshot = moneySetUndo.get(id);
      if (!snapshot || snapshot.sha !== view.sha256) {
        return failure('nothingToUndo', "There's nothing to undo.");
      }
      const current = moneyRecords.get(view.sha256);
      if (!current || JSON.stringify(current) !== JSON.stringify(snapshot.written)) {
        return failure('fileChanged', 'This file changed, so nothing was changed.');
      }
      if (snapshot.previous) moneyRecords.set(view.sha256, cloneRecord(snapshot.previous));
      else moneyRecords.delete(view.sha256);
      moneySetUndo.delete(id);
      return moneyViewFor(id);
    },
    money_decide_double: (a: Record<string, unknown>) => {
      const ids = a.ids as number[];
      const decision = a.decision as 'same' | 'different' | null;
      const double = (scenario.book?.doubles ?? amounts.doubles).find((d) => answerKey(d.ids) === answerKey(ids));
      if (!double) return failure('moneyFailed', 'That answer couldn’t be saved. Try again.');
      if (decision) answers.set(answerKey(ids), decision);
      else {
        answers.delete(answerKey(ids));
      }
      // The older page reads the answer from its own list.
      double.decision = decision;
      return null;
    },
  });

  mockWindows('main');
  mockIPC(
    (cmd, args) => {
      const payload = (args ?? {}) as Record<string, unknown>;
      core.calls.push({ cmd, args: payload });
      const answer = () => {
        const started = performance.now();
        const note = () => {
          core.timings.push({ cmd, args: payload, start: started, ms: performance.now() - started });
        };
        const finish = (value: unknown) => {
          note();
          return value;
        };
        const refuse = (code: string, message?: string) => {
          note();
          return Promise.reject({ code, message: message ?? failureMessage(cmd, code) });
        };
        const configured = failures[cmd];
        if (configured) {
          const spec = typeof configured === 'string' ? { code: configured } : configured;
          const handler = handlers[cmd];
          if (!spec.after) return refuse(spec.code, spec.message);
          const failAfter = (value?: unknown) => {
            if (value && typeof (value as { then?: unknown }).then === 'function') {
              return (value as Promise<unknown>).then(
                () => refuse(spec.code, spec.message),
                () => refuse(spec.code, spec.message),
              );
            }
            return refuse(spec.code, spec.message);
          };
          if (!handler) return failAfter();
          try {
            return failAfter(handler(payload));
          } catch {
            return refuse(spec.code, spec.message);
          }
        }
        if (needsSession.has(cmd)) {
          const blocked = sessionRefusal();
          if (blocked) return refuse(blocked, status.message ?? undefined);
        }
        const handler = handlers[cmd];
        if (!handler) return refuse('internal');
        let result: unknown;
        try {
          result = handler(payload);
        } catch (error) {
          note();
          throw error;
        }
        if (result && typeof (result as { then?: unknown }).then === 'function') {
          return (result as Promise<unknown>).then(finish, (error: unknown) => {
            note();
            throw error;
          });
        }
        return finish(result);
      };
      let wait = held[cmd];
      const queue = nextHolds[cmd];
      if (queue) {
        while (queue.length && (queue[0]!.done || queue[0]!.used)) queue.shift();
        if (queue.length) {
          const gate = queue.shift()!;
          gate.used = true;
          wait = gate.promise;
        }
      }
      return wait ? wait.then(answer, answer) : answer();
    },
    { shouldMockEvents: true },
  );
  return core;
}
