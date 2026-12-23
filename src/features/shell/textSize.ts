// The size of the words. It scales the root font size, so everything measured in rem follows,
// and pages of paper, which are measured in px, keep their size.
import { getSettings, setTextSize as saveTextSize } from '../../lib/ipc';
import { isMac } from './platform';

export const STEPS = [100, 115, 130, 150, 175, 200] as const;

/** How long start waits for the saved size before showing the window without it. */
const PATIENCE_MS = 1500;

let size = 100;
let chosen = false;
let unsaved = false;
let said = 0;
let saving: Promise<unknown> = Promise.resolve();
const listeners = new Set<() => void>();

export const textSize = () => size;
/** The size on screen is not the one that will come back at the next start. */
export const textSizeUnsaved = () => unsaved;

const tell = () => listeners.forEach((listener) => listener());

export function onTextSize(listener: () => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

const clean = (value: unknown) => ((STEPS as readonly unknown[]).includes(value) ? (value as number) : 100);

function apply(next: number) {
  size = next;
  document.documentElement.style.fontSize = next === 100 ? '' : `${next}%`;
  tell();
}

function say(text: string) {
  let region = document.querySelector<HTMLElement>('[data-text-size-said]');
  if (!region) {
    region = document.body.appendChild(document.createElement('div'));
    region.className = 'sr';
    region.setAttribute('aria-live', 'polite');
    region.dataset.textSizeSaid = '';
  }
  // A new node each time, so that the same words are spoken again.
  const words = document.createElement('span');
  words.textContent = text;
  region.replaceChildren(words);
}

function choose(next: number, atEnd = '') {
  const words = `Text size ${next}%`;
  const turn = ++said;
  if (next === size) return say(`${words}${atEnd}`);
  chosen = true;
  unsaved = false;
  apply(next);
  say(words);
  // One save at a time, so that a held key cannot leave an older size on disk.
  saving = saving
    .then(() => (next === size ? saveTextSize(next) : undefined))
    .catch(() => {
      if (turn !== said) return;
      unsaved = true;
      tell();
      say(`${words}. It couldn’t be saved.`);
    });
}

export function stepTextSize(by: 1 | -1) {
  const at = STEPS.indexOf(size as (typeof STEPS)[number]);
  choose(STEPS[at + by] ?? size, by > 0 ? ', the largest' : ', the smallest');
}

export const resetTextSize = () => choose(100);

function keys(mac: boolean) {
  return (event: KeyboardEvent) => {
    // AltGr arrives as Ctrl and Alt together, and types a character.
    if (!(mac ? event.metaKey : event.ctrlKey) || event.altKey) return;
    const bigger = event.key === '=' || event.key === '+' || event.code === 'NumpadAdd';
    const smaller = event.key === '-' || event.key === '_' || event.code === 'NumpadSubtract';
    // On some layouts, French among them, the unshifted zero key types something else.
    const reset = event.key === '0' || event.code === 'Digit0' || event.code === 'Numpad0';
    if (!bigger && !smaller && !reset) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (reset) resetTextSize();
    else stepTextSize(bigger ? 1 : -1);
  };
}

/**
 * Listens for the keys and puts the saved size in place. Call it before the first screen is
 * drawn: the keys listener then hears them first, and nothing jumps.
 */
export async function startTextSize(mac = isMac()): Promise<() => void> {
  const listener = keys(mac);
  window.addEventListener('keydown', listener, true);
  const read = getSettings()
    .then((settings) => {
      if (!chosen) apply(clean(settings.textSize));
    })
    .catch(() => {});
  let timer: ReturnType<typeof setTimeout> | undefined;
  await Promise.race([read, new Promise((done) => (timer = setTimeout(done, PATIENCE_MS)))]);
  clearTimeout(timer);
  return () => window.removeEventListener('keydown', listener, true);
}

export function resetTextSizeForTests() {
  unsaved = false;
  apply(100);
  chosen = false;
  saving = Promise.resolve();
}
