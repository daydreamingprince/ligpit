// A stand-in for the Rust core, used by tests and by the development page only.
import { emit } from '@tauri-apps/api/event';
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import {
  SHELVES, type FileEdits, type FileView, type ImportedFile, type OcrProgress, type ShelfSummary, type VaultInspect, type VaultStatus,
} from '../lib/ipc';
import { fake, type FakePaper } from './papers';

export interface Scenario {
  status?: Partial<VaultStatus>;
  inbox?: FakePaper[];
  /** Files already in the drawers, per drawer, with the last filename. */
  shelves?: [number, string | null][];
  mute?: boolean;
  syncKind?: VaultStatus['syncKind'];
  /** Commands that fail, with the error code they fail with. */
  failures?: Partial<Record<string, string>>;
  dropped?: ImportedFile[];
  pageImage?: (paper: FakePaper, maxPx: number) => Promise<ArrayBuffer>;
  picked?: string | string[] | null;
  pageCount?: number;
  /** What `vault_inspect` says about a folder, by path. Others are new and writable. */
  folders?: Record<string, Partial<VaultInspect>>;
  /** Undo finds the old name taken. */
  nameTaken?: boolean;
}

export interface FakeCore {
  calls: { cmd: string; args: Record<string, unknown> }[];
  filed: { id: number; edits: FileEdits }[];
  called: (cmd: string) => Record<string, unknown>[];
  drag: (type: 'enter' | 'leave' | 'drop', paths?: string[]) => Promise<void>;
  progress: (progress: Partial<OcrProgress>) => Promise<void>;
  add: (paper: FakePaper) => void;
  finishReading: (id: number) => Promise<void>;
  fail: (cmd: string, code: string | null) => void;
  /** Keeps a command unanswered until the returned function is called. */
  hold: (cmd: string) => () => void;
  setStatus: (status: Partial<VaultStatus>) => void;
  inbox: () => number[];
}

const DOCUMENTS = '/made-up/Documents';
const failure = (code: string) => Promise.reject({ code, message: 'Fake failure.' });

export function installFakeCore(scenario: Scenario = {}): FakeCore {
  const papers = new Map((scenario.inbox ?? []).map((p) => [p.view.id, p]));
  let inbox: FileView[] = (scenario.inbox ?? []).map((p) => p.view);
  const shelves: ShelfSummary[] = SHELVES.map((shelf, i) => ({
    shelf, key: i + 1, count: scenario.shelves?.[i]?.[0] ?? 0, lastFiledTitle: scenario.shelves?.[i]?.[1] ?? null,
  }));
  let status: VaultStatus = {
    state: 'ready', vault: `${DOCUMENTS}/Ligpit Vault`, syncKind: scenario.syncKind ?? null, code: null, message: null,
    ...scenario.status,
  };
  let mute = scenario.mute ?? false;
  const failures: Partial<Record<string, string>> = { ...scenario.failures };
  const held: Partial<Record<string, Promise<void>>> = {};
  /** What each filing would be undone to. */
  const moved = new Map<number, { view: FileView; shelf: string; title: string | null }>();
  const core: FakeCore = {
    calls: [],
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
    fail: (cmd, code) => {
      if (code) failures[cmd] = code;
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
    setStatus: (next) => {
      status = { ...status, ...next };
    },
    inbox: () => inbox.map((f) => f.id),
  };

  const choose = (path: string) => {
    status = { ...status, state: 'ready', vault: path, code: null, message: null };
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
    get_settings: () => ({ vaultPath: status.vault, mute }),
    set_mute: (a) => {
      mute = a.mute as boolean;
      return { vaultPath: status.vault, mute };
    },
    list_inbox: () => inbox,
    shelf_summary: () => shelves.map((s) => ({ ...s })),
    suggest_file: (a) => papers.get(a.id as number)!.suggestion,
    file_file: (a) => {
      const id = a.id as number;
      const edits = a.edits as FileEdits;
      const paper = papers.get(id)!;
      if (!edits.shelf) return failure('shelfRequired');
      core.filed.push({ id, edits });
      inbox = inbox.filter((f) => f.id !== id);
      const summary = shelves.find((s) => s.shelf === edits.shelf)!;
      const filename = edits.filename ?? paper.suggestion.filename;
      moved.set(id, { view: paper.view, shelf: edits.shelf, title: summary.lastFiledTitle });
      summary.count += 1;
      summary.lastFiledTitle = filename;
      return { file: { ...paper.view, shelf: edits.shelf, filename, path: `${edits.shelf}/${filename}` }, from: paper.view.path };
    },
    undo_filing: (a) => {
      const id = a.id as number;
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
    import_paths: (a) => {
      if (scenario.dropped) return scenario.dropped;
      return (a.paths as string[]).map((path, i): ImportedFile => {
        const paper = fake(900 + papers.size + i, 'receipt');
        core.add(paper);
        return {
          sourceName: path.split('/').pop()!, status: 'imported', path: paper.view.path, duplicateOf: null,
          id: paper.view.id, code: null, message: null,
        };
      });
    },
    get_page_image: (a) => {
      const paper = papers.get(a.id as number)!;
      if (paper.view.ocrState === 'needsPassword') return failure('needsPassword');
      return scenario.pageImage ? scenario.pageImage(paper, a.maxPx as number) : failure('unreadable');
    },
    get_page_count: () => scenario.pageCount ?? 1,
    'plugin:path|resolve_directory': () => DOCUMENTS,
    'plugin:path|join': (a) => (a.paths as string[]).join('/'),
    'plugin:dialog|open': () => scenario.picked ?? null,
  };

  mockWindows('main');
  mockIPC(
    (cmd, args) => {
      const payload = (args ?? {}) as Record<string, unknown>;
      core.calls.push({ cmd, args: payload });
      const answer = () => {
        const code = failures[cmd];
        if (code) return failure(code);
        const handler = handlers[cmd];
        if (!handler) return failure('internal');
        return handler(payload);
      };
      const wait = held[cmd];
      return wait ? wait.then(answer) : answer();
    },
    { shouldMockEvents: true },
  );
  return core;
}
