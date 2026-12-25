// The real UpdateSource: strings saved in the app's settings, one look a day,
// the one question after a paper was filed and on a later day, verified
// downloads, waiting for the desk to be quiet before a restart, and installing
// a kept file when Ligpit next opens. No address, version or file passes from
// the page; all of that stays in our own core commands.
import {
  onUpdateProgress, updateAckInstalled, updateAnswer, updateCheckDaily, updateCheckNow,
  updateChooseNextOpen, updateClearNextOpen, updateDownload, updateInstall, updateInstallNextOpen,
  updateMarkAsked, updateOpenDownloadPage, updateSetChecking, updateState, updateStop,
  type UpdateCheckReply, type UpdateNextOpenReply, type UpdateProgress as Progress,
  type UpdateRelease, type UpdateSnapshot,
} from '../../lib/ipc';
import type { ChangelogEntry, Token } from '../../lib/changelog';
import { setUpdateNotes } from '../whatsnew/source';
import { next, START, type Failure, type UpdateAction, type UpdateSource, type UpdateState } from './state';

export const MAX_UPDATE_NOTES_CHARS = 20_000;

export interface UpdateBackend {
  state(): Promise<UpdateSnapshot>;
  answer(yes: boolean): Promise<void>;
  setChecking(on: boolean): Promise<void>;
  markAsked(): Promise<void>;
  checkDaily(): Promise<UpdateCheckReply>;
  checkNow(): Promise<UpdateCheckReply>;
  download(): Promise<UpdateRelease>;
  stop(): Promise<void>;
  chooseNextOpen(): Promise<void>;
  clearNextOpen(): Promise<void>;
  install(): Promise<void>;
  installNextOpen(): Promise<UpdateNextOpenReply>;
  ackInstalled(): Promise<void>;
  openDownloadPage(): Promise<void>;
  onProgress(handler: (progress: Progress) => void): Promise<() => void>;
}

export interface UpdateContext {
  /** The desk has finished its first load, so hasFiled is truthful. */
  ready: boolean;
  hasFiled: boolean;
  filing: boolean;
  layerOpen: boolean;
  papersBusy: boolean;
  /** The window is on screen; hidden login starts wait for it to be shown. */
  windowShown: boolean;
}

export interface RealUpdateSource extends UpdateSource {
  start(): Promise<void>;
  stop(): void;
  setContext(context: Partial<UpdateContext>): void;
  refresh(): void;
  isAvailable(): boolean;
}

export interface RealDeps {
  backend?: UpdateBackend;
  now?: () => Date;
  schedule?: (task: () => void, ms: number) => ReturnType<typeof setInterval>;
  cancelSchedule?: (timer: ReturnType<typeof setInterval>) => void;
  autoListen?: boolean;
}

const ipcBackend: UpdateBackend = {
  state: updateState,
  answer: updateAnswer,
  setChecking: updateSetChecking,
  markAsked: updateMarkAsked,
  checkDaily: updateCheckDaily,
  checkNow: updateCheckNow,
  download: updateDownload,
  stop: updateStop,
  chooseNextOpen: updateChooseNextOpen,
  clearNextOpen: updateClearNextOpen,
  install: updateInstall,
  installNextOpen: updateInstallNextOpen,
  ackInstalled: updateAckInstalled,
  openDownloadPage: updateOpenDownloadPage,
  onProgress: onUpdateProgress,
};

/** A plain, safe entry for What's new: every note is text, never a link or markup. */
export function entryFromUpdateNotes(version: string, date: string, notes: string): ChangelogEntry | null {
  if (notes.length > MAX_UPDATE_NOTES_CHARS) return null;
  const intro: Token[] = [];
  const parts = notes.replace(/\r\n/g, '\n').split(/\n\n+/);
  parts.forEach((part, index) => {
    if (index > 0) intro.push({ type: 'text', text: '\n\n' });
    intro.push({ type: 'text', text: part });
  });
  return {
    version,
    date: /^\d{4}-\d{2}-\d{2}$/.test(date) ? date : null,
    intro,
    sections: [],
    outro: [],
  };
}

function dayOf(date: Date): string {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;
}

function codeOf(error: unknown): string {
  if (error && typeof error === 'object' && 'code' in error && typeof (error as { code?: unknown }).code === 'string') {
    return (error as { code: string }).code;
  }
  return '';
}

function failureOf(error: unknown): Failure {
  const code = codeOf(error);
  if (code === 'offline') return 'offline';
  if (code === 'stopped') return 'stopped';
  if (code === 'diskFull') return 'diskFull';
  if (code === 'storage') return 'storage';
  if (code === 'installFailed' || code === 'openFailed') return 'installFailed';
  if (code === 'noUpdate') return 'noUpdate';
  if (code === 'cannotReplace') return 'cannotReplace';
  return 'badFile';
}

const busyCodes = new Set(['papersBusy']);

export function createRealUpdateSource(deps: RealDeps = {}): RealUpdateSource {
  const backend = deps.backend ?? ipcBackend;
  const now = deps.now ?? (() => new Date());
  const schedule = deps.schedule ?? ((task, ms) => setInterval(task, ms));
  const cancelSchedule = deps.cancelSchedule ?? ((timer) => clearInterval(timer));
  let state: UpdateState = START;
  const listeners = new Set<() => void>();
  let started = false;
  let stopped = false;
  let available = false;
  let firstOpenedDay: string | null = null;
  let lastAttemptDay: string | null = null;
  let canReplace = true;
  let dailyPending = false;
  let askPending = false;
  let installing = false;
  let downloadSeq = 0;
  let stopping = false;
  let pendingNextOpen = false;
  let retryTimer: ReturnType<typeof setInterval> | null = null;
  let dailyTimer: ReturnType<typeof setInterval> | null = null;
  let stopProgress: (() => void) | null = null;
  let removeWake: (() => void) | null = null;
  const context: UpdateContext = { ready: false, hasFiled: false, filing: false, layerOpen: false, papersBusy: false, windowShown: true };

  const publish = (nextState: UpdateState) => {
    if (nextState === state) return;
    state = nextState;
    listeners.forEach((listener) => listener());
  };
  const apply = (event: UpdateAction | Parameters<typeof next>[1]) => publish(next(state, event));
  const nowIso = () => now().toISOString();

  const registerNotes = (version: string, date: string, notes: string) => {
    setUpdateNotes(entryFromUpdateNotes(version, date, notes));
  };

  const scheduleRetry = () => {
    if (retryTimer !== null || stopped) return;
    retryTimer = schedule(() => {
      if (retryTimer !== null) cancelSchedule(retryTimer);
      retryTimer = null;
      if (stopped) return;
      void maybeNextOpen();
      void maybeRestart();
    }, 500);
  };

  async function refreshDaily() {
    if (stopped || !started || !available || !state.checking || dailyPending) return;
    const today = dayOf(now());
    if (lastAttemptDay !== null && today <= lastAttemptDay) return;
    dailyPending = true;
    lastAttemptDay = today;
    try {
      const reply = await backend.checkDaily();
      if (stopped) return;
      if (reply.result === 'found' && reply.release) {
        registerNotes(reply.release.version, reply.release.date, reply.release.notes);
        apply({ type: 'found', version: reply.release.version, at: reply.at ?? nowIso() });
      } else if (reply.result === 'newest') {
        setUpdateNotes(null);
        apply({ type: 'newest', at: reply.at ?? nowIso() });
      } else if (reply.result === 'failed') {
        apply({ type: 'lookFailed' });
      }
    } catch {
      if (!stopped) apply({ type: 'lookFailed' });
    } finally {
      dailyPending = false;
      evaluateAsk();
    }
  }

  async function evaluateAsk() {
    if (stopped || !started || !available || askPending) return;
    if (state.asked || state.checking || state.phase.kind !== 'idle') return;
    if (!context.windowShown || !context.ready || !context.hasFiled || context.filing || context.layerOpen) return;
    const today = dayOf(now());
    if (!firstOpenedDay || today <= firstOpenedDay) return;
    askPending = true;
    try {
      await backend.markAsked();
      if (stopped) return;
      if (!context.windowShown || !context.ready || !context.hasFiled || context.filing || context.layerOpen) return;
      apply({ type: 'ask', firstRun: false, filing: false });
    } catch {
      // The answer could not be saved, so nothing is asked.
    } finally {
      askPending = false;
    }
  }

  async function maybeNextOpen() {
    if (stopped || !pendingNextOpen || installing) return;
    if (!context.windowShown || !context.ready || context.papersBusy || context.filing) return;
    installing = true;
    try {
      const reply = await backend.installNextOpen();
      if (stopped) return;
      if (reply.status === 'notSet') {
        pendingNextOpen = false;
        if (state.phase.kind === 'ready' && state.phase.choice === 'nextOpen' && state.phase.version) {
          apply({ type: 'show' });
        }
        return;
      }
      if (reply.status === 'discarded') {
        pendingNextOpen = false;
        setUpdateNotes(null);
        if (state.phase.kind === 'ready' && state.phase.choice === 'nextOpen') {
          publish({ ...state, phase: { kind: 'idle' } });
        }
        return;
      }
      if (reply.status === 'papersBusy') {
        scheduleRetry();
        return;
      }
      if (reply.status === 'cannotReplace') {
        pendingNextOpen = false;
        const version = reply.release?.version ?? (state.phase.kind === 'ready' ? state.phase.version : '');
        if (version) publish({ ...state, phase: { kind: 'failed', version, why: 'cannotReplace', aside: false } });
        return;
      }
      if (reply.status === 'unavailable') {
        pendingNextOpen = false;
        return;
      }
      if (reply.status === 'installing') pendingNextOpen = false;
    } catch (error) {
      if (stopped) return;
      if (busyCodes.has(codeOf(error))) {
        scheduleRetry();
      } else if (state.phase.kind === 'ready') {
        apply({ type: 'failed', why: failureOf(error) });
      }
    } finally {
      installing = false;
    }
  }

  async function maybeRestart() {
    if (stopped || installing) return;
    const phase = state.phase;
    if (phase.kind !== 'ready' || phase.choice !== 'restart') return;
    if (!context.windowShown || context.papersBusy || context.filing) return;
    installing = true;
    try {
      await backend.install();
    } catch (error) {
      if (stopped) return;
      if (busyCodes.has(codeOf(error))) {
        scheduleRetry();
      } else if (state.phase.kind === 'ready') {
        apply({ type: 'failed', why: failureOf(error) });
      }
    } finally {
      installing = false;
    }
  }

  const send = (action: UpdateAction) => {
    if (!started || stopped) return;
    switch (action.type) {
      case 'answer': {
        if (!available) return;
        const yes = action.yes;
        void backend.answer(yes).then(() => {
          if (stopped) return;
          apply(action);
          if (yes) void refreshDaily();
          else evaluateAsk();
        }).catch(() => {});
        return;
      }
      case 'setChecking': {
        if (!available) return;
        const on = action.on;
        void backend.setChecking(on).then(() => {
          if (stopped) return;
          apply(action);
          if (on) void refreshDaily();
        }).catch(() => {});
        return;
      }
      case 'checkNow': {
        if (!available) return;
        apply(action);
        void backend.checkNow().then((reply) => {
          if (stopped) return;
          if (reply.result === 'found' && reply.release) {
            registerNotes(reply.release.version, reply.release.date, reply.release.notes);
            apply({ type: 'found', version: reply.release.version, at: reply.at ?? nowIso() });
          } else if (reply.result === 'newest') {
            setUpdateNotes(null);
            apply({ type: 'newest', at: reply.at ?? nowIso() });
          } else {
            apply({ type: 'lookFailed' });
          }
        }).catch(() => {
          if (!stopped) apply({ type: 'lookFailed' });
        });
        return;
      }
      case 'download': {
        if (!available) return;
        if (!canReplace) {
          apply({ type: 'failed', why: 'cannotReplace' });
          return;
        }
        const seq = ++downloadSeq;
        stopping = false;
        apply(action);
        void backend.download().then((release) => {
          if (stopped || seq !== downloadSeq || stopping) return;
          stopping = false;
          registerNotes(release.version, release.date, release.notes);
          apply({ type: 'downloaded' });
        }).catch((error: unknown) => {
          if (stopped || seq !== downloadSeq) return;
          if (stopping || codeOf(error) === 'stopped') {
            stopping = false;
            return;
          }
          const why = failureOf(error);
          if (state.phase.kind === 'downloading') {
            const version = state.phase.version;
            // The failed news keeps the version from the phase.
            void version;
            apply({ type: 'failed', why });
          }
        });
        return;
      }
      case 'stop': {
        if (state.phase.kind !== 'downloading') return;
        stopping = true;
        downloadSeq += 1;
        apply(action);
        void backend.stop().catch(() => {});
        return;
      }
      case 'later':
        apply(action);
        return;
      case 'show':
        if (state.phase.kind === 'ready' && state.phase.choice === 'nextOpen') {
          void backend.clearNextOpen().catch(() => {});
        }
        apply(action);
        return;
      case 'restart':
        apply(action);
        void maybeRestart();
        return;
      case 'onNextOpen': {
        if (state.phase.kind !== 'ready') return;
        const version = state.phase.version;
        void backend.chooseNextOpen().then(() => {
          if (stopped) return;
          apply(action);
        }).catch((error: unknown) => {
          if (stopped) return;
          if (state.phase.kind === 'ready') {
            publish({ ...state, phase: { kind: 'failed', version, why: failureOf(error), aside: false } });
          }
        });
        return;
      }
      case 'openDownloadPage':
        void backend.openDownloadPage().catch(() => {});
        apply(action);
        return;
      case 'doneLeft':
        apply(action);
        void backend.ackInstalled().catch(() => {});
        return;
    }
  };

  const source: RealUpdateSource = {
    getState: () => state,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    send,
    isAvailable: () => available,
    async start() {
      if (started || stopped) return;
      started = true;
      if (deps.autoListen !== false && typeof window !== 'undefined') {
        const wake = () => source.refresh();
        window.addEventListener('focus', wake);
        document.addEventListener('visibilitychange', wake);
        removeWake = () => {
          window.removeEventListener('focus', wake);
          document.removeEventListener('visibilitychange', wake);
        };
      }
      try {
        stopProgress = await backend.onProgress((progress) => {
          if (stopped || state.phase.kind !== 'downloading') return;
          apply({ type: 'progress', received: progress.received, total: progress.total });
        });
      } catch {
        stopProgress = null;
      }
      let snapshot: UpdateSnapshot;
      try {
        snapshot = await backend.state();
      } catch {
        available = false;
        return;
      }
      if (stopped) return;
      available = snapshot.available;
      canReplace = snapshot.canReplace;
      firstOpenedDay = snapshot.firstOpenedDay;
      lastAttemptDay = snapshot.lastAttemptDay;
      let base: UpdateState = {
        ...START,
        checking: snapshot.available && snapshot.checking,
        asked: snapshot.asked,
        lastChecked: snapshot.lastChecked,
        look: 'none',
      };
      if (snapshot.installed) {
        base = next(base, { type: 'installed', version: snapshot.installed.version, date: snapshot.installed.date });
      } else if (snapshot.cached) {
        registerNotes(snapshot.cached.version, snapshot.cached.date, snapshot.cached.notes);
        base = next(base, { type: 'found', version: snapshot.cached.version, at: snapshot.lastChecked ?? nowIso() });
        base = next(base, { type: 'download' });
        base = next(base, { type: 'downloaded' });
        if (snapshot.nextOpen) {
          base = next(base, { type: 'onNextOpen' });
          pendingNextOpen = true;
        }
      }
      publish(base);
      dailyTimer = schedule(() => source.refresh(), 60_000);
      source.refresh();
      await evaluateAsk();
    },
    stop() {
      stopped = true;
      removeWake?.();
      removeWake = null;
      if (dailyTimer !== null) cancelSchedule(dailyTimer);
      if (retryTimer !== null) cancelSchedule(retryTimer);
      dailyTimer = null;
      retryTimer = null;
      stopProgress?.();
      stopProgress = null;
      if (state.phase.kind === 'downloading') void backend.stop().catch(() => {});
    },
    setContext(patch) {
      Object.assign(context, patch);
      const busy = context.papersBusy || context.filing;
      if (state.papersBusy !== busy) apply({ type: 'papers', busy });
      if (busy) return;
      void maybeNextOpen();
      void maybeRestart();
      void evaluateAsk();
    },
    refresh() {
      if (stopped || !started) return;
      void refreshDaily();
      void evaluateAsk();
      if (pendingNextOpen) void maybeNextOpen();
      void maybeRestart();
    },
  };
  return source;
}

/** The main window creates the real source and passes it into App. */
export function isRealUpdateSource(source: UpdateSource | undefined): source is RealUpdateSource {
  return !!source && typeof (source as RealUpdateSource).setContext === 'function';
}
