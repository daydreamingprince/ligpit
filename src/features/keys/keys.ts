// The keys card, as data. Each group names the handler it was read from, and keys.test.ts
// compares the two, so a key cannot be listed without working, or work without being listed.
import { PLACES as SHELL_PLACES } from '../shell/places';

/** The code that handles the keys, named after where it lives. */
export type Handler = 'app' | 'card' | 'word' | 'menu' | 'grid' | 'drawer' | 'search' | 'preview' | 'money' | 'layer' | 'size' | 'remove';

export type Place = 'desk' | 'empty' | 'grid' | 'drawer' | 'search' | 'preview' | 'coming' | 'money' | 'qr';

export interface Row {
  words: string;
  /** The keys as handled: `event.key` values, `Mod+` for Cmd or Ctrl, `1-6` for the drawers. */
  codes: string[];
}

export interface Group {
  title: string;
  from: Handler;
  rows: Row[];
}

const row = (words: string, ...codes: string[]): Row => ({ words, codes });
const placeRows = SHELL_PLACES.map((place) => row(place.label, place.key.toLowerCase()));

export const GROUPS = {
  paper: {
    title: 'This paper', from: 'app',
    rows: [row('File it', 'Enter'), row('Choose a drawer', '1-6'), row('Look closer', ' ')],
  },
  remove: { title: 'Removing', from: 'remove', rows: [row('Remove a paper (asks first)', 'r', 'Delete')] },
  waiting: {
    title: 'Waiting papers', from: 'app',
    rows: [row('Next paper', 'ArrowDown', 'ArrowRight', 'j'), row('Previous paper', 'ArrowUp', 'ArrowLeft', 'k'), row('First or last paper', 'Home', 'End')],
  },
  anywhere: {
    title: 'Anywhere', from: 'app',
    rows: [
      row('Search', 'Mod+k'), row('Add files', 'Mod+o'), row('Undo the last change', 'Mod+z'),
      row('Sound on or off', 'm'), row('Close what is open, or go back', 'Escape'),
      ...placeRows,
    ],
  },
  otherDrawer: { title: 'Drawers', from: 'app', rows: [row('Open another drawer', '1-6')] },
  drawers: { title: 'Drawers', from: 'app', rows: [row('Open a drawer', '1-6')] },
  card: { title: 'This card', from: 'card', rows: [row('Open or close', '?'), row('Close', 'Escape'), row('Move between its parts', 'Tab')] },
  word: {
    title: 'Changing a word', from: 'word',
    rows: [row('Keep what you typed', 'Enter'), row('Put the old word back', 'Escape')],
  },
  menu: {
    title: 'In the list of drawers', from: 'menu',
    rows: [
      row('Move up or down', 'ArrowUp', 'ArrowDown'), row('Choose a drawer by number', '1-6'),
      row('Choose the marked drawer', 'Enter', ' '), row('Close the list', 'Escape', 'Tab'),
    ],
  },
  grid: {
    title: 'All waiting papers', from: 'grid',
    rows: [
      row('Move along a row', 'ArrowLeft', 'ArrowRight'), row('Move between rows', 'ArrowUp', 'ArrowDown', 'k', 'j'),
      row('First or last paper', 'Home', 'End'), row('Put it on the desk', 'Enter', ' '),
    ],
  },
  drawer: {
    title: 'In this drawer', from: 'drawer',
    rows: [
      row('Next paper', 'ArrowDown', 'j'), row('Previous paper', 'ArrowUp', 'k'),
      row('Ten papers on', 'PageDown'), row('Ten papers back', 'PageUp'),
      row('First or last paper', 'Home', 'End'), row('Look closer', 'Enter', ' '),
    ],
  },
  search: {
    title: 'In search', from: 'search',
    rows: [row('Move through results', 'ArrowUp', 'ArrowDown'), row('Look at the file', 'Enter'), row('Close search', 'Escape')],
  },
  preview: {
    title: 'In the large view', from: 'preview',
    rows: [
      row('Next page', 'ArrowRight', 'PageDown'), row('Previous page', 'ArrowLeft', 'PageUp'),
      row('Zoom in', '+', '='), row('Zoom out', '-'), row('Fit the page', '0'), row('Close', 'Escape', ' '),
    ],
  },
  money: {
    title: 'In Money', from: 'money',
    rows: [
      row('Month or year', 'y'), row('Spending or Money in', 'i'), row('Cover amounts', 'h'),
      row('Settle them one by one', 's'), row('Month or year before', 'ArrowLeft'), row('Month or year after', 'ArrowRight'),
      row('Move between lines', 'ArrowUp', 'ArrowDown'), row('Back to desk', 'Escape'),
      row('Print', 'Mod+p'), row('Undo the last change', 'Mod+z'),
    ],
  },
  size: {
    title: 'Text size', from: 'size',
    rows: [row('Bigger text', 'Mod++'), row('Smaller text', 'Mod+-'), row('Text at 100%', 'Mod+0')],
  },
  layer: {
    title: 'While it is open', from: 'layer',
    rows: [row('Search', 'Mod+k'), row('Move between controls', 'Tab')],
  },
} satisfies Record<string, Group>;

type Name = keyof typeof GROUPS;

export const PLACES: Record<Place, { title: string; groups: Name[] }> = {
  // Search opens with its field ready for typing, where "?" is a letter, so its keys are here too.
  desk: { title: 'Keys on the desk', groups: ['paper', 'remove', 'waiting', 'anywhere', 'word', 'menu', 'search', 'size', 'card'] },
  empty: { title: 'Keys on the desk', groups: ['drawers', 'anywhere', 'search', 'size', 'card'] },
  grid: { title: 'Keys for waiting papers', groups: ['grid', 'remove', 'drawers', 'anywhere', 'size', 'card'] },
  drawer: { title: 'Keys in a drawer', groups: ['drawer', 'remove', 'otherDrawer', 'anywhere', 'word', 'menu', 'size', 'card'] },
  search: { title: 'Keys in search', groups: ['search', 'layer', 'size', 'card'] },
  preview: { title: 'Keys in the large view', groups: ['preview', 'remove', 'layer', 'size', 'card'] },
  coming: { title: 'Keys in Coming Up', groups: ['anywhere', 'size', 'card'] },
  money: { title: 'Keys in Money', groups: ['money', 'anywhere', 'size', 'card'] },
  qr: { title: 'Keys in QR codes', groups: ['anywhere', 'size', 'card'] },
};

/** Which place the person is in, from what is on screen. */
export function placeNow(): Place | null {
  // About and What's new keep their own keys; the card stays out of their way.
  if (document.querySelector('.about, .news, .snap-scrim')) return null;
  if (document.querySelector('.preview')) return 'preview';
  if (document.querySelector('.scrim .search')) return 'search';
  if (document.querySelector('.shelfview')) return 'drawer';
  if (document.querySelector('.allview')) return 'grid';
  for (const place of ['coming', 'money', 'qr'] as const) if (document.querySelector(`.${place}`)) return place;
  return document.querySelector('.desk') ? 'desk' : 'empty';
}

const NAMES: Record<string, [string, string]> = {
  ArrowUp: ['↑', 'Up arrow'], ArrowDown: ['↓', 'Down arrow'], ArrowLeft: ['←', 'Left arrow'], ArrowRight: ['→', 'Right arrow'],
  Delete: ['Delete', 'Delete'], Enter: ['Enter', 'Enter'], Escape: ['Esc', 'Escape'], ' ': ['Space', 'Space'], PageUp: ['Page Up', 'Page Up'],
  PageDown: ['Page Down', 'Page Down'], '1-6': ['1 – 6', '1 to 6'], '+': ['+', 'Plus'], '=': ['=', 'Equals'],
  '-': ['−', 'Minus'], '?': ['?', 'Question mark'],
};

/** What is printed on the key cap, and what a screen reader says. */
export function cap(code: string, mac: boolean): [string, string] {
  if (mac && code === 'Delete') return ['⌦', 'Forward delete'];
  if (code.startsWith('Mod+')) {
    const [shown, spoken] = cap(code.slice(4), mac);
    return mac ? [`⌘ ${shown}`, `Command ${spoken}`] : [`Ctrl ${shown}`, `Control ${spoken}`];
  }
  return NAMES[code] ?? [code.length === 1 ? code.toUpperCase() : code, code.length === 1 ? code.toUpperCase() : code];
}
