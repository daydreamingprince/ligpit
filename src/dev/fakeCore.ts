// A stand-in for the Rust core, used by tests and by the development page only.
import { emit } from '@tauri-apps/api/event';
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import {
  SHELVES, type FileEdits, type FileView, type ImportedFile, type OcrProgress, type OcrState, type Shelf, type ShelfSummary, type SuggestionView, type VaultInspect, type VaultStatus,
} from '../lib/ipc';
import { buildPaper } from '../features/desk/paperModel';
import { fake, type FakePaper } from './papers';

export interface Scenario {
  status?: Partial<VaultStatus>;
  inbox?: FakePaper[];
  /** Files already in the drawers, per drawer, with the last filename. */
  shelves?: [number, string | null][];
  mute?: boolean;
  textSize?: number;
  syncKind?: VaultStatus['syncKind'];
  /** Commands that fail, with the error code and optional message they fail with. */
  failures?: Partial<Record<string, string | { code: string; message?: string }>>;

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
  /** Shop names for the made-up papers in the drawers. */
  stores?: string[];
  /** Documents folder used by the folder picker and default Vault path. */
  documents?: string;
  /** Simulates a slow copy: one file lands every this many milliseconds, with progress events. */
  importDelayMs?: number;
  /** Papers Ligpit found in the folder instead of copying in. */
  onlyCopy?: number[];
  /** The drive has no Trash or Recycle Bin. */
  noTrash?: boolean;
}

export interface FakeCore {
  calls: { cmd: string; args: Record<string, unknown> }[];
  timings: { cmd: string; args: Record<string, unknown>; start: number; ms: number }[];
  filed: { id: number; edits: FileEdits }[];
  called: (cmd: string) => Record<string, unknown>[];
  drag: (type: 'enter' | 'leave' | 'drop', paths?: string[]) => Promise<void>;
  progress: (progress: Partial<OcrProgress>) => Promise<void>;
  add: (paper: FakePaper) => void;
  finishReading: (id: number) => Promise<void>;
  fail: (cmd: string, code: string | null, message?: string) => void;
  /** Keeps a command unanswered until the returned function is called. */
  hold: (cmd: string) => () => void;
  /** Adds a name taken by another program after the first suggestion was shown. */
  externalTake: (shelf: Shelf, year: number, filename: string) => void;
  setStatus: (status: Partial<VaultStatus>) => void;
  inbox: () => number[];
}

const DOCUMENTS = '/made-up/Documents';
const failure = (code: string, message = 'Fake failure.') => Promise.reject({ code, message });

export function installFakeCore(scenario: Scenario = {}): FakeCore {
  const documents = scenario.documents ?? DOCUMENTS;
  const windows = documents.includes('\\') && !documents.includes('/');
  const joinPath = (parts: string[]) => parts.join(windows ? '\\' : '/');
  const papers = new Map((scenario.inbox ?? []).map((p) => [p.view.id, p]));
  let inbox: FileView[] = (scenario.inbox ?? []).map((p) => p.view);
  const shelves: ShelfSummary[] = SHELVES.map((shelf, i) => ({
    shelf, key: i + 1, count: scenario.shelves?.[i]?.[0] ?? 0, lastFiledTitle: scenario.shelves?.[i]?.[1] ?? null,
  }));
  let status: VaultStatus = {
    state: 'ready', vault: joinPath([documents, 'Ligpit Vault']), syncKind: scenario.syncKind ?? null, code: null, message: null, recovery: [],
    ...scenario.status,
  };
  let mute = scenario.mute ?? false;
  let textSize = scenario.textSize ?? 100;
  const failures: Partial<Record<string, string | { code: string; message?: string }>> = { ...scenario.failures };
  const held: Partial<Record<string, Promise<void>>> = {};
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
  const taken = new Set((scenario.takenNames ?? []).map((name) => name.toLowerCase()));
  const shown = new Map<number, { base: string; filename: string; shelf: Shelf | null; year: number }>();
  const filedUndo = new Map<number, { entry: MovedPaper; shelves: ShelfSummary[] }>();
  const exhaustedUndo = new Set<number>();
  // Made-up papers already in the drawers, so an opened drawer holds as many as it counts.
  const drawn = new Map<number, FakePaper>();
  const paperFor = (id: number) => papers.get(id) ?? drawn.get(id);
  /** Removed papers, with what it takes to put each one back. */
  const binned = new Map<number, { view: FileView; entry?: MovedPaper; waiting: boolean; title: string | null }>();
  const cloneMoved = (entry: MovedPaper): MovedPaper => ({
    ...entry, view: { ...entry.view }, current: { ...entry.current },
  });
  const snapshotFiled = (id: number) => ({
    entry: cloneMoved(moved.get(id)!),
    shelves: shelves.map((shelf) => ({ ...shelf })),
  });
  const viewOf = (id: number): FileView | undefined => moved.get(id)?.current ?? paperFor(id)?.view;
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
  const splitExtension = (name: string): [string, string] => {
    const at = name.lastIndexOf('.');
    return at > 0 ? [name.slice(0, at), name.slice(at)] : [name, ''];
  };
  const sanitizeName = (raw: string, ext: string): string => {
    const suffix = ext ? `.${ext}` : '';
    const wanted = raw
      .normalize('NFC')
      .replace(/[<>:"/\\|?*\u0000-\u001f]/g, ' ')
      .replace(/\s+/g, ' ')
      .trim();
    const keepsSuffix = !!suffix && wanted.toLowerCase().endsWith(suffix.toLowerCase());
    let name = wanted.replace(/^[. ]+|[. ]+$/g, '');
    if (keepsSuffix) {
      if (!name.toLowerCase().endsWith(suffix.toLowerCase())) name = `untitled${suffix}`;
    } else {
      if (!name || name === '.' || name === '..') name = 'untitled';
      if (suffix && !name.toLowerCase().endsWith(suffix.toLowerCase())) name = `${name}${suffix}`;
    }
    if (name.length > 120) {
      const [stem, tail] = splitExtension(name);
      name = `${stem.slice(0, Math.max(1, 120 - tail.length - 4)).trimEnd()}${tail}`;
    }
    return name;
  };
  const numberedName = (name: string, sequence: number): string => {
    const [stem, ext] = splitExtension(name);
    return `${stem} (${sequence})${ext}`;
  };
  const uniqueName = (shelf: Shelf, year: number, name: string, id: number): string => {
    const used = new Set<string>();
    for (const [otherId, entry] of moved) {
      if (otherId !== id && entry.shelf === shelf && entry.year === year) used.add(entry.filename.toLowerCase());
    }
    for (const view of already(shelf)) {
      if (view.year === year && view.id !== id) used.add(view.filename.toLowerCase());
    }
    for (const other of taken) {
      if (other.startsWith(`${shelf}/${year}/`)) used.add(other.slice(`${shelf}/${year}/`.length));
    }
    let candidate = name;
    let sequence = 2;
    while (used.has(candidate.toLowerCase())) candidate = numberedName(name, sequence++);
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
  const editOptional = (edit: string | undefined, fallback: string | null | undefined) =>
    edit === undefined ? fallback ?? null : edit.trim() || null;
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
      views.push({
        ...made.view, shelf: shelf as FileView['shelf'], date, year, filename, path: `${shelf}/${year}/${filename}`,
      });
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
  const textOf = (id: number) => {
    const p = paperFor(id)!;
    return [p.suggestion.store, p.suggestion.item, 'Total 12.00', 'Keep this for your records.'].filter(Boolean).join('\n');
  };
  const scheduleReading = (id: number) => {
    setTimeout(() => {
      const view = resolveView(id);
      if (!view || view.ocrState !== 'queued') return;
      const running: FileView = { ...view, ocrState: 'running', ocrDetail: null };
      setLiveView(id, running);
      void core.progress({
        files: [{ relPath: running.path, state: 'running', detail: null }],
        total: 1, completed: 0, running: 1, queued: 0, waiting: 0, failed: 0,
      }).catch(() => undefined);
      setTimeout(() => {
        const current = resolveView(id);
        if (!current || current.ocrState !== 'running') return;
        const done: FileView = {
          ...current, ocrState: 'done', ocrDetail: null, ocrEngine: current.ocrEngine ?? 'fake',
        };
        setLiveView(id, done);
        void core.progress({
          files: [{ relPath: done.path, state: 'done', detail: null }],
          total: 1, completed: 1, running: 0, queued: 0, waiting: 0, failed: 0,
        }).catch(() => undefined);
      }, 0);
    }, 0);
  };
  const describeOne = (id: number, edits?: FileEdits): SuggestionView | { error: { code: string; message: string } } => {
    const paper = papers.get(id);
    if (!paper) return { error: { code: 'notFound', message: 'This file isn’t in the index any more.' } };
    const ext = paper.view.ext;
    const date = edits?.date ?? paper.suggestion.date;
    const year = Number(date.slice(0, 4));
    const shelf = (edits?.shelf ?? paper.suggestion.shelf ?? null) as Shelf | null;
    const reworded = edits !== undefined
      && (edits.date !== undefined || edits.store !== undefined || edits.item !== undefined);
    const base = edits?.filename
      ? sanitizeName(edits.filename, ext)
      : reworded
        ? buildPaper(paper.view, paper.suggestion, { date: edits!.date, store: edits!.store, item: edits!.item }, true).filename
        : paper.suggestion.filename;
    const filename = shelf ? uniqueName(shelf, year, base, id) : base;
    shown.set(id, { base, filename, shelf, year });
    return {
      ...paper.suggestion,
      date,
      store: edits?.store !== undefined ? editOptional(edits.store, paper.suggestion.store) : paper.suggestion.store,
      item: edits?.item !== undefined ? editOptional(edits.item, paper.suggestion.item) : paper.suggestion.item,
      shelf,
      filename,
      baseFilename: base,
    };
  };
  const core: FakeCore = {
    calls: [],
    timings: [],
    filed: [],
    called: (cmd) => core.calls.filter((c) => c.cmd === cmd).map((c) => c.args),
    drag: (type, paths = []) => emit(`tauri://drag-${type}`, { paths, position: { x: 100, y: 100 } }),
    progress: (p) => emit('ocr-progress', { files: [], total: 0, completed: 0, running: 0, queued: 0, waiting: 0, failed: 0, ...p }),
    add: (paper) => {
      papers.set(paper.view.id, paper);
      inbox = [...inbox, paper.view];
    },
    finishReading: async (id) => {
      const paper = papers.get(id)!;
      paper.view = { ...paper.view, ocrState: 'done' };
      inbox = inbox.map((f) => (f.id === id ? paper.view : f));
      await core.progress({ files: [{ relPath: paper.view.path, state: 'done', detail: null }], total: 1, completed: 1 });
    },
    fail: (cmd, code, message) => {
      if (code) failures[cmd] = message ? { code, message } : code;
      else delete failures[cmd];
    },
    hold: (cmd) => {
      let release!: () => void;
      held[cmd] = new Promise((resolve) => (release = resolve));
      return () => {
        delete held[cmd];
        release();
      };
    },
    externalTake: (shelf, year, filename) => {
      taken.add(`${shelf}/${year}/${filename.toLowerCase()}`);
    },
    setStatus: (next) => {
      status = { ...status, ...next };
    },
    inbox: () => inbox.map((f) => f.id),
  };

  const choose = (path: string) => {
    status = { ...status, state: 'ready', vault: path, code: null, message: null, recovery: [] };
    return { vault: path, syncKind: status.syncKind };
  };

  const handlers: Record<string, (args: Record<string, unknown>) => unknown> = {
    vault_status: () => status,
    vault_inspect: (a): VaultInspect => ({
      path: a.path as string, exists: false, writable: true, hasFiles: false, isVault: false,
      syncKind: scenario.syncKind ?? null, ...scenario.folders?.[a.path as string],
    }),
    vault_choose: (a) => choose(a.path as string),
    vault_use_existing: (a) => choose(a.path as string),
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
    shelf_summary: () => shelves.map((s) => ({ ...s })),
    suggest_file: (a) => {
      const described = describeOne(a.id as number, a.edits as FileEdits | undefined);
      if ('error' in described) return failure(described.error.code);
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
      const edits = a.edits as FileEdits;
      const paper = papers.get(id)!;
      if (!edits.shelf) return failure('shelfRequired');
      if (!(SHELVES as readonly string[]).includes(edits.shelf)) return failure('invalidShelf');
      const summary = shelves.find((s) => s.shelf === edits.shelf)!;
      const date = edits.date ?? paper.suggestion.date;
      const year = Number(date.slice(0, 4));
      // Like the real core, changed words make a new name: the one shown under "Saved as".
      const reworded = edits.date !== undefined || edits.store !== undefined || edits.item !== undefined;
      const { date: typedDate, store: typedStore, item: typedItem } = edits;
      const base = edits.filename
        ? sanitizeName(edits.filename, paper.view.ext)
        : reworded
          ? buildPaper(paper.view, paper.suggestion, { date: typedDate, store: typedStore, item: typedItem }, true).filename
          : paper.suggestion.filename;
      const stored = shown.get(id);
      const exact = edits.filename
        ? base
        : stored && stored.base === base && stored.shelf === edits.shelf && stored.year === year
          ? stored.filename
          : null;
      const shelf = edits.shelf;
      const owner = (name: string): 'own' | 'other' | null => {
        if (taken.has(`${shelf}/${year}/${name.toLowerCase()}`)) return 'other';
        for (const [otherId, entry] of moved) {
          if (otherId !== id && entry.shelf === shelf && entry.year === year
            && entry.filename.toLowerCase() === name.toLowerCase()) return 'own';
        }
        for (const view of already(shelf)) {
          if (view.year === year && view.id !== id && view.filename.toLowerCase() === name.toLowerCase()) return 'other';
        }
        return null;
      };
      let filename: string;
      if (exact !== null) {
        const takenBy = owner(exact);
        if (takenBy === 'other') return failure('filenameTaken');
        if (takenBy === 'own') {
          const numberingBase = stored?.base ?? base;
          filename = uniqueName(edits.shelf, year, numberingBase, id);
        } else {
          filename = exact;
        }
      } else {
        filename = uniqueName(edits.shelf, year, base, id);
      }
      const store = editOptional(edits.store, paper.suggestion.store);
      const item = editOptional(edits.item, paper.suggestion.item);
      const dueDate = edits.dueDate === undefined
        ? paper.suggestion.reminder?.date ?? null
        : edits.dueDate.trim() || null;
      const current: FileView = {
        ...paper.view, shelf: edits.shelf, year, date, store, item, dueDate, filename,
        path: `${edits.shelf}/${year}/${filename}`,
      };
      core.filed.push({ id, edits });
      inbox = inbox.filter((f) => f.id !== id);
      shown.delete(id);
      moved.set(id, {
        view: paper.view, shelf: edits.shelf, title: summary.lastFiledTitle,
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
      const entry = ensureFiled(id);
      if (!entry) return failure('notFiled');
      const shelf = a.shelf as Shelf;
      if (!(SHELVES as readonly string[]).includes(shelf)) return failure('invalidShelf');
      const dateArg = typeof a.date === 'string' && a.date.trim() ? a.date.trim() : null;
      if (dateArg && !/^\d{4}-\d{2}-\d{2}$/.test(dateArg)) return failure('invalidDate');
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
      filedUndo.set(id, snapshot);
      exhaustedUndo.delete(id);
      return { file: entry.current, from };
    },
    rename_file: (a) => {
      const id = a.id as number;
      const entry = ensureFiled(id);
      if (!entry) return failure('notFiled');
      const raw = String(a.name ?? '').trim();
      if (!raw) return failure('invalidName');
      const filenameInput = sanitizeName(raw, entry.current.ext);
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
      filedUndo.set(id, snapshot);
      exhaustedUndo.delete(id);
      return { file: entry.current, from };
    },
    rotate_file: (a) => {
      const id = a.id as number;
      const view = resolveView(id);
      if (!view) return failure('notFound');
      const step = a.clockwise ? 90 : 270;
      const rotatedDeg = ((view.rotatedDeg || 0) + step) % 360;
      setLiveView(id, { ...view, rotatedDeg });
      return resolveView(id)!;
    },
    read_again: (a) => {
      const id = a.id as number;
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
      const view = binned.has(id) ? undefined : asKept(id);
      if (!view) return failure('notFound');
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
      if (scenario.noTrash) return failure('noTrash');
      const view = binned.has(id) ? undefined : asKept(id);
      if (!view) return failure('notFound');
      const waiting = inbox.some((f) => f.id === id);
      const entry = waiting ? undefined : ensureFiled(id);
      const summary = entry && shelves.find((s) => s.shelf === entry.shelf)!;
      binned.set(id, { view, entry, waiting, title: summary?.lastFiledTitle ?? null });
      if (summary) {
        summary.count -= 1;
        if (summary.lastFiledTitle === entry.filename) summary.lastFiledTitle = null;
      }
      inbox = inbox.filter((f) => f.id !== id);
      moved.delete(id);
      return { file: view };
    },
    restore_removed: (a) => {
      const id = a.id as number;
      const kept = binned.get(id);
      if (!kept) return failure('undoUnavailable');
      binned.delete(id);
      if (kept.entry) {
        moved.set(id, kept.entry);
        const summary = shelves.find((s) => s.shelf === kept.entry!.shelf)!;
        summary.count += 1;
        summary.lastFiledTitle = kept.title;
      }
      if (kept.waiting) inbox = [...inbox, kept.view].sort((x, y) => x.id - y.id);
      return { file: kept.view, restoredName: 'original' };
    },
    show_in_folder: (a) => {
      const id = a.id as number;
      if (!resolveView(id)) return failure('notFound');
      return null;
    },
    undo_filing: (a) => {
      const id = a.id as number;
      const snapshot = filedUndo.get(id);
      if (snapshot) {
        filedUndo.delete(id);
        shelves.forEach((summary, index) => Object.assign(summary, snapshot.shelves[index]!));
        const restored = cloneMoved(snapshot.entry);
        moved.set(id, restored);
        exhaustedUndo.add(id);
        return { file: restored.current, restoredName: 'original' };
      }
      if (exhaustedUndo.has(id)) return failure('undoUnavailable');
      const before = moved.get(id);
      if (!before) return failure('undoUnavailable');
      moved.delete(id);
      const summary = shelves.find((s) => s.shelf === before.shelf)!;
      summary.count -= 1;
      summary.lastFiledTitle = before.title;
      const filename = scenario.nameTaken ? before.view.filename.replace(/(\.\w+)$/, ' (2)$1') : before.view.filename;
      const view = { ...before.view, filename, path: `Inbox/${filename}` };
      papers.get(id)!.view = view;
      inbox = [...inbox, view].sort((x, y) => x.id - y.id);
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
      const view = resolveView(a.id as number);
      if (!view) return failure('notFound');
      const paper = paperFor(a.id as number)!;
      if (paper.gone) return failure('fileMissing');
      if (view.ocrState === 'needsPassword') return failure('needsPassword');
      return scenario.pageImage ? scenario.pageImage({ ...paper, view }, a.maxPx as number) : failure('unreadable');
    },
    get_page_count: () => scenario.pageCount ?? 1,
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
      const docs = [...papers.values()].filter((p) => !binned.has(p.view.id)).map((p) => {
        const view = viewOf(p.view.id) ?? p.view;
        const filed = moved.has(p.view.id) ? moved.get(p.view.id)!.shelf : null;
        return {
          p, view, filed, name: view.filename,
          // A paper not read yet, or one that could not be read, can match on its name only.
          body: ['done', 'partial', 'noText'].includes(view.ocrState) ? textOf(p.view.id) : '',
          date: view.date ?? null,
        };
      });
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
      const view = asKept(a.id as number);
      if (!view) return failure('notFound');
      return view;
    },
    list_shelf: (a) => {
      const now = [...moved.values()].filter((m) => m.shelf === a.shelf).map((m) => m.current);
      return [...now, ...already(a.shelf as string)].sort((x, y) => y.date!.localeCompare(x.date!));
    },
    get_preview_text: (a) => {
      const view = resolveView(a.id as number);
      if (!view) return failure('notFound');
      return { id: view.id, state: view.ocrState, text: view.ocrState === 'done' ? textOf(view.id) : '', engine: 'fake', detail: null };
    },
    'plugin:path|resolve_directory': () => documents,
    'plugin:path|join': (a) => joinPath(a.paths as string[]),
    'plugin:dialog|open': () => scenario.picked ?? null,
  };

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
        const configured = failures[cmd];
        if (configured) {
          const spec = typeof configured === 'string' ? { code: configured } : configured;
          if (spec.code === 'moveFailed' && spec.message?.startsWith('This file moved')) {
            const handler = handlers[cmd];
            if (handler) {
              try {
                const result = handler(payload);
                if (result && typeof (result as { then?: unknown }).then === 'function') {
                  void (result as Promise<unknown>).catch(() => undefined);
                }
              } catch {
                // The answer still reports that the file moved.
              }
            }
          }
          return failure(spec.code, spec.message).then(finish, (error: unknown) => {
            note();
            throw error;
          });
        }
        const handler = handlers[cmd];
        if (!handler) return failure('internal').then(finish, (error: unknown) => {
          note();
          throw error;
        });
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
      const wait = held[cmd];
      return wait ? wait.then(answer, answer) : answer();
    },
    { shouldMockEvents: true },
  );
  return core;
}
