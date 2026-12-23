// The desk's state. One small store outside React so that a second key press
// always sees what the first one did, however fast it follows.
import { useSyncExternalStore } from 'react';
import {
  errorCode, fileFile, getPageCount, getSettings, importPaths, listInbox, setMute, shelfSummary,
  suggestFile, undoFiling, vaultStatus, vaultUseExisting, SHELVES,
  type FileEdits, type FileView, type ImportedFile, type OcrProgress, type Shelf, type ShelfSummary,
  type SuggestionView, type SyncKind, type UndoResult,
} from '../../lib/ipc';
import { safeName, titleFromFilename } from './format';
import { NOTES } from './messages';
import { movedButNotChecked, refusal } from '../look/refusals';
import { buildPaper, editsForEngine, plainSentence, stateOf, type Edits, type Paper } from './paperModel';
import { forgetPages } from './pageImages';
import { playSound } from './sounds';

export type Phase = 'loading' | 'first' | 'missing' | 'problem' | 'desk';

export interface Slip {
  id: number;
  message: string;
  shelf?: Shelf;
  ms: number;
  /** Offers to take the latest filing back. */
  undo?: boolean;
}

export interface Notice {
  lines: string[];
  names: string[];
  /** Files that are already in the folder, and where. */
  known?: { name: string; id: number | null; at: string }[];
}

export interface Filed {
  file: FileView;
  shelf: Shelf;
  title: string;
}

/** Where a paper's file is once the engine has answered. */
type Where = 'desk' | 'drawer';

/** One filing, kept so it can be taken back. */
interface Filing extends Filed {
  done: Promise<Where>;
  /** Moved or renamed since, so this filing is no longer what Undo takes back. */
  moved?: boolean;
  copy: { cancel: () => void } | null;
  undone: boolean;
}

export interface State {
  phase: Phase;
  vaultPath: string | null;
  syncKind: SyncKind | null;
  /** One plain sentence when the folder, settings or index cannot be used. */
  problem: string | null;
  settingsUnreadable: boolean;
  files: FileView[];
  suggestions: Record<number, SuggestionView>;
  /** The name last resolved by the engine for a paper's current edits and drawer. */
  filenames: Record<number, string>;
  edits: Record<number, Edits>;
  byHand: Record<number, boolean>;
  currentId: number | null;
  shelves: ShelfSummary[];
  /** Moves on screen that the engine has not confirmed yet. */
  pending: Partial<Record<Shelf, number>>;
  /** This session's filings, oldest first: the last one is what Undo takes back. */
  filed: Filing[];
  progress: OcrProgress | null;
  slowRead: boolean;
  pages: Record<number, number>;
  mute: boolean;
  /** False until the saved setting is read, so a muted app never opens the sound device. */
  muteKnown: boolean;
  slip: Slip | null;
  /** The drawer marked by the latest filing, until its slip or that filing is undone. */
  mark: Shelf | null;
  notice: Notice | null;
  announcement: { id: number; text: string };
  view: 'desk' | 'all';
  gridFilter: 'all' | 'look';
  menuOpen: boolean;
  nudge: boolean;
  /** Counts changes to papers made outside the desk, so open lists read them again. */
  touched: { n: number; id: number | null };
}

/** Draws the flying copy. `cancel` removes it if the move did not happen. */
export type Flight = (paper: Paper, onLanded?: () => void) => { cancel: () => void } | null;

const SLOW_READ_MS = 12_000;
const TAKES = 'Ligpit takes PDF, JPEG, PNG, WebP, TIFF and HEIC files.';

/** Several files refused for one reason share a sentence, after their count. */
const WHY: Record<string, string> = {
  folder: 'Folders can’t be added. Add the files inside instead.',
  link: 'Links can’t be added. Add the files themselves instead.',
  emptyFile: 'They are empty.',
  notDownloaded: 'They aren’t downloaded yet. Download them, then add them again.',
  tooLarge: 'They are too large.',
  notFound: 'They aren’t there any more.',
};

const initial = (): State => ({
  phase: 'loading', vaultPath: null, syncKind: null, problem: null, settingsUnreadable: false,
  files: [], suggestions: {}, filenames: {}, edits: {}, byHand: {}, currentId: null, shelves: [], pending: {},
  filed: [], progress: null, slowRead: false, pages: {}, mute: false, muteKnown: false, slip: null, mark: null,
  notice: null, announcement: { id: 0, text: '' }, view: 'desk', gridFilter: 'all', menuOpen: false, nudge: false,
  touched: { n: 0, id: null },
});

export class DeskStore {
  private state = initial();
  private listeners = new Set<() => void>();
  private counter = 0;
  private gone = new Set<number>();
  private asking = new Set<number>();
  private askQueue: number[] = [];
  /** Described before the latest reading: keep showing it, and ask again. */
  private stale = new Set<number>();
  private filenameSeq = new Map<number, number>();
  /** The latest description asked for each paper: an earlier answer arriving late is dropped. */
  private askSeq = new Map<number, number>();
  private generation = 0;
  /** What was not added, from every drop since the notice was last dismissed. */
  private leftOut: ImportedFile[] = [];
  private built = new WeakMap<FileView, { from: readonly unknown[]; paper: Paper }>();
  /** Lists of waiting papers asked for, and the newest one shown: an older one is dropped. */
  private lists = 0;
  private listed = 0;
  /** What reading last said about each path, for a list that was asked for before it said so. */
  private heard = new Map<string, { n: number; state: FileView['ocrState']; detail: string | null }>();
  private news = 0;
  /** The last move asked of the engine for each paper, so the next one waits its turn. */
  private moves = new Map<number, Promise<Where>>();
  /** Papers shown back on the desk before the engine has moved their files. */
  private returning = new Map<number, FileView>();
  private asked = 0;
  private applied = 0;
  private checking = false;
  private slowTimer: ReturnType<typeof setTimeout> | undefined;
  /** Invalidates a flight that lands after its mark has already ended. */
  private markToken = 0;
  /** The last move or rename made in an open drawer: Undo takes that back first. */
  private change: { id: number; back: string } | null = null;
  private line: Promise<unknown> = Promise.resolve();

  getState = () => this.state;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  private set(patch: Partial<State>) {
    this.state = { ...this.state, ...patch };
    this.listeners.forEach((listener) => listener());
  }

  /** The same object until something about this paper changes, so its row is not drawn again. */
  private build(file: FileView): Paper {
    const { suggestions, filenames, edits, byHand } = this.state;
    const from = [suggestions[file.id], edits[file.id], byHand[file.id], filenames[file.id]] as const;
    const kept = this.built.get(file);
    if (kept && kept.from.every((value, i) => value === from[i])) return kept.paper;
    const paper = buildPaper(file, from[0] ?? null, from[1] ?? {}, !!from[2], from[3]);
    this.built.set(file, { from, paper });
    return paper;
  }

  paper(id: number | null): Paper | null {
    const file = this.state.files.find((f) => f.id === id);
    return file ? this.build(file) : null;
  }

  papers(): Paper[] {
    return this.state.files.map((file) => this.build(file));
  }

  current = () => this.paper(this.state.currentId);

  announce = (text: string) => this.set({ announcement: { id: ++this.counter, text } });

  say = (message: string, shelf?: Shelf, ms = 8000) => {
    this.markToken += 1;
    this.set({ slip: { id: ++this.counter, message, shelf, ms }, mark: null });
    this.announce(message);
  };

  hideSlip = () => {
    this.markToken += 1;
    this.set({ slip: null, mark: null });
  };
  dismissNotice = () => {
    this.leftOut = [];
    this.set({ notice: null });
  };

  /* ----- opening the folder ----- */

  async start() {
    try {
      void getSettings()
        .then((s) => this.set({ mute: s.mute, muteKnown: true }))
        .catch(() => this.set({ muteKnown: true }));
      const status = await vaultStatus();
      const common = { vaultPath: status.vault, syncKind: status.syncKind };
      if (status.state === 'noVault') this.set({ ...common, phase: 'first' });
      else if (status.state === 'missing') this.set({ ...common, phase: 'missing' });
      else if (status.state === 'error') {
        if (status.code === 'settingsUnreadable') this.set({ ...common, phase: 'first', settingsUnreadable: true });
        else this.set({ ...common, phase: 'problem', problem: status.code === 'indexFailed' ? NOTES.indexUnreadable : status.message });
      } else {
        this.set(common);
        await this.open();
      }
    } catch (error) {
      this.fail(error);
    }
  }

  /** Shows the desk for the folder that is now open. */
  async open(vaultPath?: string) {
    this.generation += 1;
    this.markToken += 1;
    this.gone.clear();
    this.asking.clear();
    this.askQueue = [];
    this.stale.clear();
    this.filenameSeq.clear();
    this.leftOut = [];
    this.heard.clear();
    this.moves.clear();
    this.returning.clear();
    this.change = null;
    forgetPages();
    if (this.state.phase === 'problem' || this.state.phase === 'missing') this.set({ phase: 'loading' });
    this.set({
      files: [], suggestions: {}, filenames: {}, edits: {}, byHand: {}, currentId: null, filed: [], pending: {}, slip: null, mark: null,
      shelves: [], pages: {}, notice: null, progress: null, problem: null, view: 'desk', vaultPath: vaultPath ?? this.state.vaultPath,
    });
    await this.reload();
    if (this.state.phase !== 'problem' && this.state.phase !== 'missing') this.set({ phase: 'desk' });
  }

  /** Try again: ask how the folder is before doing anything to it. */
  async retry() {
    try {
      const status = await vaultStatus();
      if (status.state === 'noVault') this.set({ phase: 'first' });
      else if (status.state === 'missing') {
        this.set({ phase: 'missing' });
        this.announce('Ligpit still can’t find your folder.');
      } else if (status.state === 'ready' && this.state.phase === 'missing') {
        this.set({ syncKind: status.syncKind });
        await this.open(status.vault ?? undefined);
      } else await this.retryFolder();
    } catch (error) {
      this.fail(error);
    }
  }

  /** The window is in front again: a drive may have been unplugged or put back. */
  async checkFolder() {
    const { phase } = this.state;
    if (this.checking || (phase !== 'desk' && phase !== 'missing')) return;
    this.checking = true;
    try {
      const status = await vaultStatus();
      if (status.state === 'missing') this.set({ phase: 'missing', vaultPath: status.vault ?? this.state.vaultPath });
      else if (status.state === 'ready' && this.state.phase === 'missing') await this.open(status.vault ?? undefined);
    } catch {
      // Nothing to report: the next command will say what is wrong.
    } finally {
      this.checking = false;
    }
  }

  async retryFolder(path = this.state.vaultPath) {
    if (!path) return;
    try {
      const choice = await vaultUseExisting(path);
      this.set({ syncKind: choice.syncKind });
      await this.open(choice.vault);
    } catch (error) {
      this.fail(error);
    }
  }

  private fail(error: unknown) {
    const code = errorCode(error);
    if (code === 'vaultChanged') void this.reload();
    else if (code === 'vaultMissing') this.set({ phase: 'missing' });
    else if (code === 'noVault') this.set({ phase: 'first' });
    else if (code === 'indexFailed') this.set({ phase: 'problem', problem: NOTES.indexUnreadable });
    else if (code === 'vaultUnavailable') this.set({ phase: 'problem', problem: 'Ligpit couldn’t open your folder. Choose it again or pick another one.' });
    else if (this.state.phase === 'desk') this.say(NOTES.fault, undefined, 12000);
    else this.set({ phase: 'problem', problem: NOTES.fault });
  }

  async reload(retry = true): Promise<void> {
    const generation = this.generation;
    const list = ++this.lists;
    const before = this.news;
    try {
      const [inbox, shelves] = await Promise.all([listInbox(), shelfSummary()]);
      if (generation !== this.generation || list < this.listed) return;
      this.listed = list;
      let files = inbox
        .filter((file) => !this.gone.has(file.id))
        .map((file) => {
          const said = this.heard.get(file.path);
          return said && said.n > before ? { ...file, ocrState: said.state, ocrDetail: said.detail } : file;
        });
      for (const file of this.returning.values()) files = withPaper(files, file);
      const currentId = files.some((f) => f.id === this.state.currentId)
        ? this.state.currentId
        : (files.find((f) => stateOf(f, false) !== 'reading') ?? files[0])?.id ?? null;
      this.set({ files, shelves, currentId, view: files.length ? this.state.view : 'desk' });
      this.gather();
      this.countPages();
    } catch (error) {
      if (errorCode(error) === 'vaultChanged' && retry) return this.reload(false);
      this.fail(error);
    }
  }

  /* ----- suggestions ----- */

  private gather() {
    const { files, suggestions, byHand, currentId } = this.state;
    const wanted = files.filter(
      (f) => (!suggestions[f.id] || this.stale.has(f.id)) && !this.asking.has(f.id) && stateOf(f, !!byHand[f.id]) !== 'reading',
    );
    for (const file of wanted) {
      if (!this.askQueue.includes(file.id)) this.askQueue.push(file.id);
    }
    // The paper on the desk is asked about first.
    this.askQueue.sort((a, b) => Number(b === currentId) - Number(a === currentId));
    this.ask();
  }

  /** Shared details may have changed: ask about every waiting paper again. */
  private refreshWaiting() {
    for (const file of this.state.files) this.stale.add(file.id);
    this.gather();
  }

  private ask() {
    while (this.asking.size < 4 && this.askQueue.length) {
      const id = this.askQueue.shift()!;
      const generation = this.generation;
      this.asking.add(id);
      this.stale.delete(id);
      const turn = (this.askSeq.get(id) ?? 0) + 1;
      this.askSeq.set(id, turn);
      const late = () => generation !== this.generation || this.askSeq.get(id) !== turn;
      suggestFile(id)
        .then((suggestion) => {
          if (late()) return;
          const draft = this.state.edits[id];
          if (draft && Object.keys(draft).length > 0) {
            this.set({ suggestions: { ...this.state.suggestions, [id]: suggestion } });
            this.refreshFilename(id);
          } else {
            this.set({
              suggestions: { ...this.state.suggestions, [id]: suggestion },
              filenames: { ...this.state.filenames, [id]: suggestion.filename },
            });
          }
        })
        .catch((error: unknown) => {
          const code = errorCode(error);
          if (code === 'notFound' || code === 'fileMissing' || code === 'vaultChanged') void this.reload();
        })
        .finally(() => {
          if (late()) return;
          this.asking.delete(id);
          // It changed while the answer was on its way.
          if (this.stale.has(id)) this.gather();
          else this.ask();
        });
    }
  }

  /** Asks the engine for the saved name of this paper's current words and drawer. */
  private refreshFilename(id: number) {
    const file = this.state.files.find((f) => f.id === id);
    const suggestion = this.state.suggestions[id];
    if (!file || !suggestion) return;
    const edits = this.state.edits[id] ?? {};
    const paper = buildPaper(file, suggestion, edits, !!this.state.byHand[id]);
    const payload = editsForEngine(paper, edits);
    const seq = (this.filenameSeq.get(id) ?? 0) + 1;
    this.filenameSeq.set(id, seq);
    const generation = this.generation;
    suggestFile(id, payload)
      .then((found) => {
        if (generation !== this.generation || this.filenameSeq.get(id) !== seq) return;
        this.set({ filenames: { ...this.state.filenames, [id]: found.filename } });
      })
      .catch(() => {});
  }

  private countPages() {
    const file = this.state.files.find((f) => f.id === this.state.currentId);
    if (!file || file.ext.toLowerCase() !== 'pdf' || this.state.pages[file.id]) return;
    getPageCount(file.id)
      .then((count) => this.set({ pages: { ...this.state.pages, [file.id]: count } }))
      .catch(() => {});
  }

  progress = (progress: OcrProgress) => {
    let unknown = false;
    let changed = false;
    const files = [...this.state.files];
    for (const update of progress.files) {
      this.heard.set(update.relPath, { n: ++this.news, state: update.state, detail: update.detail });
      const index = files.findIndex((f) => f.path === update.relPath);
      if (index < 0) {
        unknown ||= update.relPath.startsWith('Inbox/');
        continue;
      }
      const file = files[index]!;
      if (file.ocrState === update.state && file.ocrDetail === update.detail) continue;
      files[index] = { ...file, ocrState: update.state, ocrDetail: update.detail };
      this.stale.add(file.id);
      this.asking.delete(file.id);
      changed = true;
    }
    this.set({ progress, files });
    this.watchSlowReading(progress);
    if (unknown) void this.reload();
    else if (changed) this.refreshWaiting();
  };

  private watchSlowReading(progress: OcrProgress) {
    const busy = progress.running + progress.queued > 0;
    if (!busy || progress.completed > 0) {
      clearTimeout(this.slowTimer);
      this.slowTimer = undefined;
      if (this.state.slowRead) this.set({ slowRead: false });
    } else {
      this.slowTimer ??= setTimeout(() => this.set({ slowRead: true }), SLOW_READ_MS);
    }
  }

  /* ----- adding files ----- */

  async add(paths: string[]) {
    if (!paths.length || this.state.phase !== 'desk') return;
    if (!this.state.mute) playSound('arrive');
    const generation = this.generation;
    try {
      const results = await importPaths(paths);
      // Another folder is open now: what was said about this drop is not about it.
      if (generation !== this.generation) return;
      const added = results.filter((r) => r.status === 'imported').length;
      const said = noticeFor(results)?.lines ?? [];
      // The same file left out twice is still one file.
      const key = (r: ImportedFile) => `${r.status} ${r.code} ${r.sourceName}`;
      const unread = results.filter((r) => r.status !== 'imported' || r.id === null);
      const again = new Set(unread.map(key));
      // A file added after all is no longer left out.
      const nowIn = new Set(results.filter((r) => r.status === 'imported').map((r) => r.sourceName));
      this.leftOut = [...this.leftOut.filter((r) => !again.has(key(r)) && !nowIn.has(r.sourceName)), ...unread];
      this.set({ notice: noticeFor(this.leftOut) });
      await this.reload();
      const count = added === 1 ? 'Added 1 file to Inbox' : added ? `Added ${added} files to Inbox` : '';
      const words = [count && said.length ? `${count}.` : count, ...said].filter(Boolean).join(' ');
      if (words) this.announce(words);
    } catch (error) {
      this.fail(error);
    }
  }

  /* ----- choosing ----- */

  select = (id: number) => {
    if (id === this.state.currentId || !this.state.files.some((f) => f.id === id)) return;
    this.set({ currentId: id, menuOpen: false, nudge: false });
    this.gather();
    this.countPages();
    const paper = this.current();
    if (paper) this.announce(plainSentence(paper));
  };

  step = (by: number) => {
    const index = this.state.files.findIndex((f) => f.id === this.state.currentId);
    const next = this.state.files[index + by];
    if (next) this.select(next.id);
  };

  byHand = (id: number) => {
    this.set({ byHand: { ...this.state.byHand, [id]: true } });
    this.gather();
  };

  private clearFilename(id: number) {
    this.filenameSeq.set(id, (this.filenameSeq.get(id) ?? 0) + 1);
    const { [id]: _old, ...rest } = this.state.filenames;
    return rest;
  }

  edit = (id: number, patch: Edits) => {
    const filenames = this.clearFilename(id);
    this.set({ edits: { ...this.state.edits, [id]: { ...this.state.edits[id], ...patch } }, filenames });
    this.refreshFilename(id);
  };

  /** Puts a slot back to whatever it was before an edit. */
  restore = (id: number, previous: Edits) => {
    const filenames = this.clearFilename(id);
    this.set({ edits: { ...this.state.edits, [id]: previous }, filenames });
    this.refreshFilename(id);
  };

  /** Puts the old date back where the typed one could not be read. False if there was none. */
  dropUnreadDates = () => {
    const id = this.state.currentId;
    const edits = id === null ? undefined : this.state.edits[id];
    if (id === null || !edits || (edits.badDate === undefined && edits.badRemind === undefined)) return false;
    this.edit(id, { badDate: undefined, badRemind: undefined });
    return true;
  };

  chooseShelf = (shelf: Shelf) => {
    const paper = this.current();
    if (!paper) return;
    if (paper.state === 'reading') this.byHand(paper.id);
    this.edit(paper.id, { shelf });
    this.set({ menuOpen: false, nudge: false });
    this.announce(`Drawer: ${shelf}`);
  };

  openMenu = (menuOpen: boolean) => this.set({ menuOpen });

  showGrid = (gridFilter: 'all' | 'look' = 'all') => this.set({ view: 'all', gridFilter, menuOpen: false });
  showDesk = () => this.set({ view: 'desk' });

  async toggleMute() {
    const mute = !this.state.mute;
    this.set({ mute, muteKnown: true });
    this.announce(mute ? 'Sound off' : 'Sound on');
    try {
      await setMute(mute);
    } catch {
      this.say('That setting couldn’t be saved. It holds until you close Ligpit.');
    }
  }

  /* ----- filing ----- */

  file(flight?: Flight) {
    const paper = this.current();
    // A paper still being read, or not yet described, is never filed.
    if (!paper || !paper.ready) return;
    if (paper.unread.date !== null || paper.unread.remind !== null) {
      this.announce('Change the date, or press Escape to put the old one back.');
      return;
    }
    if (!paper.shelf) {
      this.set({ nudge: true, menuOpen: true });
      this.announce('Choose a drawer first, keys 1 to 6.');
      return;
    }
    this.change = null;
    const shelf = paper.shelf;
    const id = paper.id;
    const edits = editsForEngine(paper, this.state.edits[id] ?? {});
    const index = this.state.files.findIndex((f) => f.id === id);
    const files = this.state.files.filter((f) => f.id !== id);
    const next =
      files.slice(index).find((f) => stateOf(f, !!this.state.byHand[f.id]) !== 'reading') ??
      files.slice(0, index).reverse().find((f) => stateOf(f, !!this.state.byHand[f.id]) !== 'reading') ??
      files[0];
    const token = ++this.markToken;
    this.set({ mark: null });
    const filing: Filing = {
      file: paper.file, shelf, title: titleFromFilename(paper.filename),
      copy: flight?.(paper, () => {
        if (this.markToken === token) this.set({ mark: shelf });
      }) ?? null, undone: false, done: Promise.resolve('desk'),
    };
    this.gone.add(id);
    this.returning.delete(id);
    this.adjust(shelf, 1);
    this.set({
      files,
      currentId: next?.id ?? null,
      filed: [...this.state.filed, filing],
      menuOpen: false, nudge: false, slip: null,
    });
    this.gather();
    this.countPages();
    if (!this.state.mute) playSound('filed');
    const after = this.current();
    this.announce(`Filed ${paper.title} in ${shelf}. ${after ? `Next: ${plainSentence(after)}` : 'Your desk is clear.'}`);

    const before = this.moves.get(id);
    const send = () => this.send(filing, edits);
    filing.done = before
      ? before.then((where) => {
          if (where === 'desk') return send();
          // The earlier Undo was refused, so the file never left its drawer: this press changed nothing.
          this.adjust(shelf, -1);
          this.markToken += 1;
          this.set({ filed: this.state.filed.filter((f) => f !== filing), mark: null });
          return where;
        })
      : send();
    this.moves.set(id, filing.done);
  }

  private send(filing: Filing, edits: FileEdits): Promise<Where> {
    const { shelf, file } = filing;
    const generation = this.generation;
    return fileFile(file.id, edits).then(
      (result): Where => {
        if (generation !== this.generation) return 'drawer';
        filing.title = titleFromFilename(result.file.filename);
        this.set({
          filed: [...this.state.filed],
          slip: filing.undone ? this.state.slip : { id: ++this.counter, message: `Filed in ${shelf}.`, shelf, ms: 8000, undo: true },
        });
        this.refreshWaiting();
        this.touch(file.id);
        void this.settle(shelf, 1);
        return 'drawer';
      },
      (error: unknown): Where => {
        if (generation !== this.generation) return 'desk';
        const code = errorCode(error);
        const message = (error as { message?: string }).message;
        if (code === 'indexFailed') {
          // The file has moved; only the index is behind.
          this.refreshWaiting();
          this.say(NOTES.indexError, shelf, 12000);
          void this.settle(shelf, 1);
          return 'drawer';
        }
        if (movedButNotChecked(code, message)) {
          // The file has moved; only a later check is behind. Do not put it back in Inbox.
          this.refreshWaiting();
          this.say(refusal(code, 'moved', message), shelf, 12000);
          void this.settle(shelf, 1);
          void this.reload();
          return 'drawer';
        }
        this.adjust(shelf, -1);
        // Already taken back on screen: there is nothing left to put right.
        if (filing.undone) return 'desk';
        filing.copy?.cancel();
        this.gone.delete(file.id);
        this.markToken += 1;
        // A list of drawers or a half-typed word belongs to the paper in front, so that one stays.
        const busy = this.state.menuOpen || !!document.activeElement?.closest('.say [role="textbox"]');
        this.set({
          files: withPaper(this.state.files, file),
          currentId: busy ? (this.state.currentId ?? file.id) : file.id,
          filed: this.state.filed.filter((f) => f !== filing),
          mark: null,
        });
        // New words inside: what was worked out for the old file no longer counts.
        if (code === 'fileChanged') {
          const { [file.id]: _old, ...suggestions } = this.state.suggestions;
          this.set({ suggestions });
        }
        this.refreshWaiting();
        if (code === 'filenameTaken') {
          const filenames = this.clearFilename(file.id);
          this.set({ filenames });
          this.refreshFilename(file.id);
          this.say('That name was taken while you waited. Check the new name, then file it again.', shelf, 12000);
          return 'desk';
        }
        if (code === 'vaultChanged') void this.reload();
        else if (code === 'vaultMissing') this.set({ phase: 'missing' });
        else if (code === 'fileChanged' || code === 'notDownloaded') {
          // The engine's own sentence says what happened and what to do.
          this.say((error as { message?: string }).message || NOTES.fault, shelf, 20_000);
          void this.reload();
        } else if (code === 'fileMissing' || code === 'notFound') {
          this.say(NOTES.fileGone, undefined, 12000);
          void this.reload();
        } else if (code === 'detailsWaiting') {
          this.say(refusal(code, 'moved'), shelf, 12000);
          void this.reload();
        } else this.say(NOTES.moveFailed, shelf, 12000);
        return 'desk';
      },
    );
  }

  /* ----- undo ----- */

  /** Takes back the latest filing. The paper returns at once; its file follows. */
  undo = () => {
    const change = this.change;
    if (change && this.state.phase === 'desk') {
      this.change = null;
      this.markToken += 1;
      this.set({ slip: null, mark: null });
      void this.inTurn(() => this.takeBack(change));
      return;
    }
    const filing = [...this.state.filed].reverse().find((f) => !f.moved);
    if (this.state.phase !== 'desk' || !filing) return;
    const { file, shelf } = filing;
    const id = file.id;
    const generation = this.generation;
    filing.undone = true;
    filing.copy?.cancel();
    this.gone.delete(id);
    this.returning.set(id, file);
    this.adjust(shelf, -1);
    this.markToken += 1;
    this.set({
      files: withPaper(this.state.files, file),
      filed: this.state.filed.filter((f) => f !== filing),
      currentId: id, menuOpen: false, nudge: false, slip: null, mark: null,
    });
    this.countPages();

    const done: Promise<Where> = filing.done.then(async (where): Promise<Where> => {
      if (generation !== this.generation) return where;
      // The paper may have been filed again while this was waiting its turn.
      const latest = () => this.moves.get(id) === done;
      if (where === 'desk') {
        this.returning.delete(id);
        this.adjust(shelf, 1);
        if (latest()) this.say(NOTES.putBack, shelf);
        return 'desk';
      }
      try {
        const result = await undoFiling(id);
        if (generation === this.generation) this.putBack(shelf, result, latest());
        return 'desk';
      } catch (error) {
        if (generation !== this.generation) return 'drawer';
        const code = errorCode(error);
        if (code === 'indexFailed') {
          // The file is back; only the index is behind.
          this.returning.delete(id);
          this.say(NOTES.indexError, shelf, 12000);
          this.touch(id);
          void this.settle(shelf, -1);
          return 'desk';
        }
        this.leaveInDrawer(id);
        this.adjust(shelf, 1);
        if (code === 'undoUnavailable') this.say(NOTES.undoRefused, shelf, 20_000);
        else {
          // It may work later, so it can be asked again.
          filing.undone = false;
          filing.done = Promise.resolve('drawer');
          this.set({ filed: [...this.state.filed, filing] });
          this.fail(error);
        }
        return 'drawer';
      }
    });
    this.moves.set(id, done);
  };

  /** A file has moved: an open drawer reads its list again. */
  private touch(id: number) {
    this.set({ touched: { n: this.state.touched.n + 1, id } });
  }

  private putBack(shelf: Shelf, { file, restoredName }: UndoResult, latest: boolean) {
    this.touch(file.id);
    void this.settle(shelf, -1);
    if (!latest) return;
    this.returning.delete(file.id);
    this.set({ files: withPaper(this.state.files, file) });
    // Its name may have changed, so ask what it is again.
    this.refreshWaiting();
    this.say(restoredName === 'changed' ? `Put back as ${safeName(file.filename)}, because the old name was taken.` : NOTES.putBack, shelf);
  }

  private leaveInDrawer(id: number) {
    this.returning.delete(id);
    this.gone.add(id);
    const index = this.state.files.findIndex((f) => f.id === id);
    if (index < 0) return;
    const files = this.state.files.filter((f) => f.id !== id);
    const currentId = this.state.currentId === id ? (files[index] ?? files.at(-1))?.id ?? null : this.state.currentId;
    this.set({ files, currentId, view: files.length ? this.state.view : 'desk' });
  }

  /* ----- papers already in a drawer ----- */

  /** One command on a filed paper at a time, in the order they were asked for. */
  inTurn<T>(work: () => Promise<T>): Promise<T> {
    const next = this.line.then(work, work);
    this.line = next.catch(() => {});
    return next;
  }

  /** A paper was turned or is being read again: the desk and every list show it as it is now. */
  turned = (file: FileView) => {
    const files = this.state.files.map((f) =>
      f.id === file.id ? { ...f, rotatedDeg: file.rotatedDeg, ocrState: file.ocrState, ocrDetail: file.ocrDetail } : f,
    );
    if (files.some((f) => f.id === file.id)) this.stale.add(file.id);
    this.set({ files, touched: { n: this.state.touched.n + 1, id: file.id } });
    this.refreshWaiting();
  };

  /** A filed paper has a new drawer, date or name. */
  async moved(file: FileView) {
    const shelf = file.shelf!;
    for (const filing of this.state.filed) {
      if (filing.file.id === file.id) Object.assign(filing, { moved: true, shelf, title: titleFromFilename(file.filename) });
    }
    this.set({ filed: [...this.state.filed], touched: { n: this.state.touched.n + 1, id: file.id } });
    this.refreshWaiting();
    await this.settle(shelf, 0);
  }

  /** Says what changed, with Undo. `back` is what to say once it is undone. */
  changed(id: number, message: string, shelf: Shelf, back: string) {
    this.change = { id, back };
    this.markToken += 1;
    this.set({ slip: { id: ++this.counter, message, shelf, ms: 8000, undo: true }, mark: null });
    this.announce(message);
  }

  private async takeBack({ id, back }: { id: number; back: string }) {
    try {
      const { file, restoredName } = await undoFiling(id);
      await this.moved(file);
      this.say(restoredName === 'changed' ? `Put back as ${safeName(file.filename)}, because the old name was taken.` : back, file.shelf ?? undefined);
    } catch (error) {
      const code = errorCode(error);
      if (code === 'indexFailed') {
        this.set({ touched: { n: this.state.touched.n + 1, id } });
        this.say(NOTES.indexError, undefined, 12000);
      } else if (code === 'undoUnavailable') this.say(NOTES.undoRefused, undefined, 20_000);
      else this.fail(error);
    }
  }

  /* ----- drawers ----- */

  private adjust(shelf: Shelf, by: number) {
    this.set({ pending: { ...this.state.pending, [shelf]: (this.state.pending[shelf] ?? 0) + by } });
  }

  /** The engine has made a move: take its counts, and stop adding that move on screen. */
  private async settle(shelf: Shelf, by: number) {
    const generation = this.generation;
    const asked = ++this.asked;
    let shelves: ShelfSummary[] | null = null;
    try {
      shelves = await shelfSummary();
    } catch {
      shelves = this.state.shelves.map((s) => (s.shelf === shelf ? { ...s, count: s.count + by } : s));
    }
    if (generation !== this.generation) return;
    // An older answer that arrives late must not replace a newer one.
    if (asked > this.applied) {
      this.applied = asked;
      this.set({ shelves });
    }
    this.adjust(shelf, -by);
  }

  /** Drawer counts and last titles, including moves still in flight. */
  drawers() {
    const { shelves, pending, filed } = this.state;
    return SHELVES.map((shelf) => {
      const summary = shelves.find((s) => s.shelf === shelf);
      const last =
        [...filed].reverse().find((f) => f.shelf === shelf)?.title ??
        (summary?.lastFiledTitle ? titleFromFilename(summary.lastFiledTitle) : null);
      return { shelf, count: Math.max(0, (summary?.count ?? 0) + (pending[shelf] ?? 0)), last };
    });
  }
}

/** The list with this paper in its place: the engine lists waiting papers oldest id first. */
function withPaper(files: FileView[], file: FileView): FileView[] {
  return [...files.filter((f) => f.id !== file.id), file].sort((a, b) => a.id - b.id);
}

/** One band per drop, saying what was not added and why. */
export function noticeFor(results: ImportedFile[]): Notice | null {
  const refused = results.filter((r) => r.status === 'notAdded');
  const known = results.filter((r) => r.status === 'duplicate' || r.status === 'alreadyInVault');
  const lines: string[] = [];
  const unsupported = refused.filter((r) => r.code === 'unsupportedType');
  if (unsupported.length === 1) lines.push(`${unsupported[0]!.sourceName} wasn’t added. ${TAKES}`);
  else if (unsupported.length > 1) lines.push(`${unsupported.length} files weren’t added. ${TAKES}`);
  const failed = refused.filter((r) => r.code === 'copyFailed' || r.code === 'readFailed' || r.code === 'changedDuringCopy');
  if (failed.length === 1) lines.push(`${failed[0]!.sourceName} couldn’t be copied. Your original is unchanged. Check free space and try again.`);
  else if (failed.length > 1) lines.push(`${failed.length} files couldn’t be copied. Your originals are unchanged. Check free space and try again.`);
  const others = refused.filter((r) => !unsupported.includes(r) && !failed.includes(r));
  for (const code of new Set(others.map((r) => r.code))) {
    const same = others.filter((r) => r.code === code);
    const why = same.length === 1 ? same[0]!.message : WHY[code ?? ''] ?? same[0]!.message;
    const who = same.length === 1 ? `${same[0]!.sourceName} wasn’t added.` : `${same.length} files weren’t added.`;
    lines.push(`${who} ${why ?? ''}`.trim());
  }
  if (known.length === 1) lines.push(`${known[0]!.sourceName} is already in your folder, so it wasn’t added again.`);
  else if (known.length > 1) lines.push(`${known.length} files are already in your folder, so they weren’t added again.`);
  const indexLater = results.find((r) => r.status === 'imported' && r.id === null);
  if (indexLater?.message) lines.push(indexLater.message);
  if (!lines.length) return null;
  const many = refused.length + known.length > 1;
  const found = known.flatMap((r) => {
    const at = r.duplicateOf ?? r.path;
    return at ? [{ name: r.sourceName, id: r.id, at }] : [];
  });
  return {
    lines, names: many ? [...refused, ...known].map((r) => r.sourceName) : [],
    ...(found.length ? { known: found } : {}),
  };
}

export const createDeskStore = () => new DeskStore();

export function useDesk(store: DeskStore): State {
  return useSyncExternalStore(store.subscribe, store.getState);
}
