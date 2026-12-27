// The update slip's states. A real source holds an UpdateState, passes every action and
// every piece of news from the updater through `next`, and does the work they ask for.

export type Failure = 'offline' | 'stopped' | 'badFile' | 'diskFull' | 'storage' | 'installFailed' | 'openFailed' | 'noUpdate' | 'cannotReplace' | 'unfinished';

export type UpdatePhase =
  /** Nothing on the desk. */
  | { kind: 'idle' }
  /** The one question. */
  | { kind: 'ask' }
  | { kind: 'available'; version: string; aside: boolean }
  /** Sizes are in bytes. `total` is null when the server does not say. */
  | { kind: 'downloading'; version: string; received: number; total: number | null }
  /** `choice` is what the person picked. With `restart`, the source restarts once papers are done. */
  | { kind: 'ready'; version: string; choice: 'none' | 'restart' | 'nextOpen' }
  /** After the restart, once. `date` is YYYY-MM-DD. */
  | { kind: 'done'; version: string; date: string }
  | { kind: 'failed'; version: string; why: Failure; aside: boolean };

export interface UpdateState {
  phase: UpdatePhase;
  /** The switch. Off until the person says yes. Saved. */
  checking: boolean;
  /** The question has been shown. Saved, so it is never asked twice. */
  asked: boolean;
  /** When Ligpit last got an answer, as an ISO date and time. Saved. */
  lastChecked: string | null;
  /** What About says about the last look. */
  look: 'none' | 'looking' | 'newest' | 'noInternet';
  /** Papers are being read or filed, so a restart must wait. */
  papersBusy: boolean;
}

/** What the person does. */
export type UpdateAction =
  | { type: 'answer'; yes: boolean }
  | { type: 'setChecking'; on: boolean }
  | { type: 'checkNow' }
  | { type: 'download' }
  | { type: 'stop' }
  | { type: 'later' }
  | { type: 'show' }
  | { type: 'restart' }
  | { type: 'onNextOpen' }
  | { type: 'openDownloadPage' }
  | { type: 'doneLeft' };

/** What the source finds out. */
export type UpdateNews =
  | { type: 'ask'; firstRun: boolean; filing: boolean }
  | { type: 'found'; version: string; at: string }
  | { type: 'newest'; at: string }
  | { type: 'lookFailed' }
  | { type: 'progress'; received: number; total: number | null }
  | { type: 'downloaded' }
  | { type: 'failed'; why: Failure }
  | { type: 'papers'; busy: boolean }
  | { type: 'installed'; version: string; date: string }
  /** The install that was under way last time never happened. */
  | { type: 'unfinished'; version: string };

export interface UpdateSource {
  getState: () => UpdateState;
  subscribe: (listener: () => void) => () => void;
  send: (action: UpdateAction) => void;
}

export const START: UpdateState = { phase: { kind: 'idle' }, checking: false, asked: false, lastChecked: null, look: 'none', papersBusy: false };

export function next(state: UpdateState, event: UpdateAction | UpdateNews): UpdateState {
  const { phase } = state;
  const to = (p: UpdatePhase): UpdateState => ({ ...state, phase: p });
  switch (event.type) {
    case 'ask':
      if (state.asked || event.firstRun || event.filing || phase.kind !== 'idle') return state;
      return { ...to({ kind: 'ask' }), asked: true };
    case 'answer':
      return phase.kind === 'ask' ? { ...to({ kind: 'idle' }), checking: event.yes } : state;
    case 'setChecking':
      return { ...state, checking: event.on, asked: true, phase: phase.kind === 'ask' ? { kind: 'idle' } : phase };
    case 'checkNow':
      return { ...state, look: 'looking' };
    case 'found': {
      const seen = { ...state, look: 'none' as const, lastChecked: event.at };
      // A download under way, or one already on disk, is not started over by a later look.
      if (phase.kind === 'downloading' || phase.kind === 'ready') return seen;
      // News of an install that did not finish stays until the person answers it.
      if (phase.kind === 'failed' && phase.why === 'unfinished') return seen;
      const aside = phase.kind === 'available' && phase.version === event.version && phase.aside;
      return { ...seen, phase: { kind: 'available', version: event.version, aside } };
    }
    case 'newest':
      return { ...state, look: 'newest', lastChecked: event.at };
    case 'lookFailed':
      // The daily look fails without a word on the desk. About says so.
      return { ...state, look: 'noInternet' };
    case 'download':
      return phase.kind === 'available' || phase.kind === 'failed' ? to({ kind: 'downloading', version: phase.version, received: 0, total: null }) : state;
    case 'progress':
      return phase.kind === 'downloading' ? to({ ...phase, received: event.received, total: event.total }) : state;
    case 'downloaded':
      return phase.kind === 'downloading' ? to({ kind: 'ready', version: phase.version, choice: 'none' }) : state;
    case 'failed':
      return 'version' in phase && phase.kind !== 'done' ? to({ kind: 'failed', version: phase.version, why: event.why, aside: false }) : state;
    case 'stop':
      return phase.kind === 'downloading' ? to({ kind: 'available', version: phase.version, aside: false }) : state;
    case 'later':
      if (phase.kind === 'failed' && (phase.why === 'openFailed' || phase.why === 'unfinished')) return to({ kind: 'idle' });
      return phase.kind === 'available' || phase.kind === 'failed' ? to({ ...phase, aside: true }) : state;
    case 'show':
      if (phase.kind === 'available' || phase.kind === 'failed') return to({ ...phase, aside: false });
      return phase.kind === 'ready' ? to({ ...phase, choice: 'none' }) : state;
    case 'restart':
      return phase.kind === 'ready' ? to({ ...phase, choice: 'restart' }) : state;
    case 'onNextOpen':
      return phase.kind === 'ready' ? to({ ...phase, choice: 'nextOpen' }) : state;
    case 'papers':
      return { ...state, papersBusy: event.busy };
    case 'installed':
      return to({ kind: 'done', version: event.version, date: event.date });
    case 'unfinished':
      return phase.kind === 'idle' ? to({ kind: 'failed', version: event.version, why: 'unfinished', aside: false }) : state;
    case 'doneLeft':
      return phase.kind === 'done' ? to({ kind: 'idle' }) : state;
    case 'openDownloadPage':
      return state;
  }
}
