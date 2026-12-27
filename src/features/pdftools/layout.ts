// The pages as they lie on the desk, and every step that can be taken back.
import type { PdfPage } from './core';

export interface Sheet extends PdfPage {
  key: string;
  turn: 0 | 90 | 180 | 270;
  /** A new file starts at this page. Never set on the first page. */
  cut: boolean;
}

export interface Layout {
  sheets: Sheet[];
  past: { sheets: Sheet[]; what: string }[];
  future: { sheets: Sheet[]; what: string }[];
  said: string;
}

export type Step =
  | { type: 'open'; pages: PdfPage[] }
  | { type: 'choose'; pages: PdfPage[] }
  | { type: 'move'; keys: string[]; to: number }
  | { type: 'turn'; keys: string[]; by: 90 | -90 }
  | { type: 'remove'; keys: string[] }
  | { type: 'cut'; key: string }
  | { type: 'restore'; key: string }
  /** Every removed page back and every split joined, in one step. */
  | { type: 'whole' }
  | { type: 'undo' }
  | { type: 'redo' };

const lay = (p: PdfPage): Sheet => ({ ...p, key: `${p.paper}:${p.index}`, turn: 0, cut: false });

export const EMPTY: Layout = { sheets: [], past: [], future: [], said: '' };

const count = (n: number) => (n === 1 ? '1 page' : `${n} pages`);

function change(state: Layout, sheets: Sheet[], what: string): Layout {
  const tidy = sheets.map((s, i) => (i === 0 && s.cut ? { ...s, cut: false } : s));
  return { sheets: tidy, past: [...state.past, { sheets: state.sheets, what }], future: [], said: what };
}

function putBack(sheets: Sheet[], back: Sheet): Sheet[] {
  // Back beside its own paper: after the page that came before it, else before the next one.
  const before = sheets.reduce((found, s, i) => (s.paper === back.paper && s.index < back.index ? i : found), -1);
  const after = sheets.findIndex((s) => s.paper === back.paper && s.index > back.index);
  const at = before >= 0 ? before + 1 : after >= 0 ? after : sheets.length;
  const next = [...sheets.slice(0, at), { ...back, cut: false }, ...sheets.slice(at)];
  // Put in front of the first page of a file, it becomes that first page.
  if (before < 0 && after >= 0 && sheets[after]!.cut) {
    next[at] = { ...back, cut: true };
    next[at + 1] = { ...sheets[after]!, cut: false };
  }
  return next;
}

export function step(state: Layout, action: Step): Layout {
  const { sheets } = state;
  switch (action.type) {
    case 'open':
      return { ...EMPTY, sheets: action.pages.map(lay) };
    case 'choose': {
      // Back from choosing again: papers already on the desk stay as they were laid.
      const chosen = new Set(action.pages.map((p) => p.paper));
      const laid = new Set(sheets.map((s) => s.paper));
      const next = [...sheets.filter((s) => chosen.has(s.paper)), ...action.pages.filter((p) => !laid.has(p.paper)).map(lay)];
      if (next.length === sheets.length && next.every((s, i) => s.key === sheets[i]!.key)) return state;
      return change(state, next, 'Changed the papers on the desk');
    }
    case 'move': {
      // `to` counts in the list without the moving pages.
      const moving = sheets.filter((s) => action.keys.includes(s.key));
      const rest = sheets.filter((s) => !action.keys.includes(s.key));
      const to = Math.max(0, Math.min(action.to, rest.length));
      // A cut belongs to the place between two pages, not to the page that moves.
      const next = [...rest.slice(0, to), ...moving, ...rest.slice(to)].map((s, i) => ({ ...s, cut: sheets[i]!.cut }));
      if (next.every((s, i) => s.key === sheets[i]!.key)) return state;
      return change(state, next, `Moved ${count(moving.length)} to place ${to + 1}`);
    }
    case 'turn':
      return change(
        state,
        sheets.map((s) => (action.keys.includes(s.key) ? { ...s, turn: ((s.turn + action.by + 360) % 360) as Sheet['turn'] } : s)),
        `Turned ${count(action.keys.length)}`,
      );
    case 'remove': {
      if (action.keys.length >= sheets.length) return { ...state, said: 'A new file needs at least one page' };
      let carried = false;
      const next: Sheet[] = [];
      for (const s of sheets) {
        if (action.keys.includes(s.key)) carried ||= s.cut;
        else {
          next.push(carried ? { ...s, cut: true } : s);
          carried = false;
        }
      }
      return change(state, next, `Removed ${count(action.keys.length)}`);
    }
    case 'restore': {
      const back = removed(state).find((s) => s.key === action.key);
      if (!back) return state;
      const next = putBack(sheets, back);
      const at = next.findIndex((s) => s.key === back.key);
      return change(state, next, `Put back 1 page at place ${at + 1}`);
    }
    case 'whole': {
      const pages = removed(state).reduce<Sheet[]>((all, s) => putBack(all, s), sheets).map((s) => ({ ...s, cut: false }));
      if (pages.length === sheets.length && !sheets.some((s) => s.cut)) return state;
      return change(state, pages, 'All the pages are together again');
    }
    case 'cut': {
      const at = sheets.findIndex((s) => s.key === action.key);
      if (at < 1) return { ...state, said: 'The first page already starts a file' };
      const cut = !sheets[at]!.cut;
      return change(state, sheets.map((s, i) => (i === at ? { ...s, cut } : s)), cut ? `Split before page ${at + 1}` : `Joined at page ${at + 1}`);
    }
    case 'undo': {
      const last = state.past.at(-1);
      if (!last) return state;
      return { sheets: last.sheets, past: state.past.slice(0, -1), future: [...state.future, { sheets, what: last.what }], said: `Undone: ${last.what}` };
    }
    case 'redo': {
      const next = state.future.at(-1);
      if (!next) return state;
      return { sheets: next.sheets, past: [...state.past, { sheets, what: next.what }], future: state.future.slice(0, -1), said: `Redone: ${next.what}` };
    }
  }
}

/** Pages taken off the desk, the latest last. A paper no longer chosen leaves no pile. */
export function removed({ sheets, past }: Layout): Sheet[] {
  const here = new Set(sheets.map((s) => s.key));
  const papers = new Set(sheets.map((s) => s.paper));
  const gone = new Map<string, Sheet>();
  past.forEach((step, i) => {
    const after = new Set((past[i + 1]?.sheets ?? sheets).map((s) => s.key));
    for (const s of step.sheets) {
      if (after.has(s.key) || here.has(s.key) || !papers.has(s.paper)) continue;
      gone.delete(s.key);
      gone.set(s.key, s);
    }
  });
  return [...gone.values()];
}

/** The runs of pages between cuts: one run is one new file. */
export function files(sheets: Sheet[]): Sheet[][] {
  const out: Sheet[][] = [];
  for (const s of sheets) {
    if (s.cut || !out.length) out.push([]);
    out.at(-1)!.push(s);
  }
  return out;
}
