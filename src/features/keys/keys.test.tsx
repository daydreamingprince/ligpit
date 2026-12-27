import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { PLACES as SHELL_PLACES } from '../shell/places';
import { cap, GROUPS, PLACES, type Handler } from './keys';
import { KeysButton } from './KeysButton';

const sources = import.meta.glob(['../../App.tsx', '../**/*.{ts,tsx}', '!../**/*.test.{ts,tsx}'], {
  query: '?raw', import: 'default', eager: true,
}) as Record<string, string>;

const source = (name: string) => Object.entries(sources).find(([path]) => path.endsWith(`/${name}`))![1];

/** The part of a file between two marks, which must both be there. */
function part(file: string, from: string, to: string) {
  const text = source(file);
  const start = text.indexOf(from);
  const end = text.indexOf(to, start);
  expect(start, `${file}: ${from}`).toBeGreaterThan(-1);
  expect(end, `${file}: ${to}`).toBeGreaterThan(start);
  return text.slice(start, end);
}

const HANDLERS: Record<Handler, () => string> = {
  app: () => part('App.tsx', 'const keys = (event: KeyboardEvent) => {', "window.addEventListener('keydown', keys)"),
  card: () => part('KeysButton.tsx', 'const keys = (event: KeyboardEvent) => {', "window.addEventListener('keydown', keys, true)"),
  word: () => part('Sentence.tsx', 'const keys = (event: KeyboardEvent<HTMLSpanElement>)', 'return ('),
  menu: () => part('Sentence.tsx', 'const keys = (event: KeyboardEvent<HTMLDivElement>)', 'return ('),
  grid: () => part('WaitingGrid.tsx', 'const keys = ', 'return ('),
  // How far each key moves is a table of its own, above the handler.
  drawer: () => part('ShelfView.tsx', 'const STEPS', '};') + part('ShelfView.tsx', 'const keys = ', 'return ('),
  search: () => part('Search.tsx', 'const keys = ', 'const layer'),
  // The lines above the first mark only stop a held key on a button.
  preview: () => part('Preview.tsx', "if (event.key === 'Escape'", 'const layer'),
  money: () => part('MoneyBook.tsx', 'const keys = (event: KeyboardEvent) => {', "window.addEventListener('keydown', keys)"),
  layer: () => part('useLayer.ts', 'const onKeyDown', 'return {'),
  remove: () => part('RemoveLayer.tsx', 'const keys = (event: KeyboardEvent) => {', "window.addEventListener('keydown', keys, true)"),
  size: () => part('textSize.ts', 'function keys(', 'export async function startTextSize'),
};

/** Every key a piece of handler code asks about. */
function handled(code: string) {
  const found = new Set<string>();
  for (const [, command, key] of code.matchAll(/(command && |\(event\.metaKey \|\| event\.ctrlKey\) && )?(?:event\.)?\bkey(?:\.toLowerCase\(\))? [!=]== '([^']+)'/g)) {
    found.add(command ? `Mod+${key}` : key!);
  }
  // Every text size key is held with Cmd or Ctrl. "=" and "_" share their caps with "+" and "-".
  if (code.includes('event.metaKey : event.ctrlKey')) {
    for (const key of [...found]) {
      found.delete(key);
      found.add(`Mod+${key === '=' ? '+' : key === '_' ? '-' : key}`);
    }
  }
  if (code.includes('/^[1-6]$/')) found.add('1-6');
  // The keys of the three places are a table in the shell.
  if (code.includes('PLACE_KEYS[')) for (const { key } of SHELL_PLACES) found.add(key.toLowerCase());
  for (const [, key] of code.matchAll(/\b(Arrow\w+|Page\w+|Home|End|[a-z]): -?(?:columns|1e9|10|1)\b/g)) found.add(key!);
  return found;
}

describe('the keys card matches the code', () => {
  it.each(Object.keys(HANDLERS) as Handler[])('lists what %s handles, and nothing else', (handler) => {
    const listed = new Set(Object.values(GROUPS).filter((g) => g.from === handler).flatMap((g) => g.rows.flatMap((r) => r.codes)));
    expect([...listed].sort()).toEqual([...handled(HANDLERS[handler]())].sort());
  });

  it('knows every file that listens for keys', () => {
    const listening = Object.entries(sources)
      .filter(([, text]) => /onKeyDown|'keydown'|useLayer\(/.test(text))
      .map(([path]) => path.split('/').pop())
      .sort();
    expect(listening).toEqual([
      // Listed on the card.
      'App.tsx', 'KeysButton.tsx', 'Preview.tsx', 'textSize.ts', 'TextSizeButton.tsx', 'Search.tsx', 'Sentence.tsx', 'ShelfView.tsx', 'WaitingGrid.tsx', 'useLayer.ts',
      'RemoveLayer.tsx', 'MoneyBook.tsx',
      // Their own screens, with Esc and Tab only, where the card does not open. UpdateSlip handles
      // Escape only when the key comes from inside its own slip, so it never takes the key from Search,
      // an open drawer, the remove question or the desk.
      'AboutScreen.tsx', 'WhatsNew.tsx', 'FolderNotices.tsx', 'UpdateSlip.tsx', 'SnapDialog.tsx',
      // The places move about their own lists and menus; the card lists what works everywhere.
      'ComingUp.tsx', 'MoneyMenu.tsx', 'QrView.tsx', 'ReminderEditor.tsx', 'ReminderTimes.tsx',
      // The PDF pages screen: its keys are named on the screen.
      'PdfDesk.tsx',
      // Only stops a held key from acting twice.
      'FiledSentence.tsx',
      // Only wakes the sound device.
      'sounds.ts',
    ].sort());
  });
});

afterEach(cleanup);

const press = (key: string, target: Element | Window = document.activeElement ?? window) =>
  act(async () => void fireEvent.keyDown(target, { key }));

describe('the keys card', () => {
  it('opens with "?", closes with Esc, and puts focus back', async () => {
    render(<><button type="button">before</button><KeysButton mac /></>);
    screen.getByText('before').focus();
    await press('?');
    expect(screen.getByRole('dialog', { name: 'Keys on the desk' })).toHaveFocus();
    expect(screen.getAllByText('⌘ K').length).toBeGreaterThan(0);
    await press('Escape');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(screen.getByText('before')).toHaveFocus();
  });

  it('lists Money’s own keys on the card in Money, in the page’s words', async () => {
    render(<><div className="money" /><KeysButton mac /></>);
    await press('?');
    const card = screen.getByRole('dialog', { name: 'Keys in Money' });
    for (const words of [
      'In Money', 'Month or year', 'Spending or Money in', 'Cover amounts', 'Settle them one by one',
      'Month or year before', 'Month or year after', 'Move between lines', 'Back to desk', 'Print', 'Undo the last change',
    ]) expect(card.textContent, words).toContain(words);
  });

  it('says Ctrl on Windows, opens from its button, and closes on a press outside', async () => {
    render(<KeysButton mac={false} />);
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Keys' })));
    expect(screen.getAllByText('Ctrl K').length).toBeGreaterThan(0);
    expect(cap('Mod+z', false)[1]).toBe('Control Z');
    await act(async () => void fireEvent.mouseDown(document.querySelector('.keys-back')!));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('leaves "?" to a field being typed in, and keeps other keys from the desk while open', async () => {
    const desk = vi.fn();
    window.addEventListener('keydown', desk);
    render(<><input aria-label="words" /><KeysButton /></>);
    screen.getByRole('textbox').focus();
    await press('?');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    screen.getByRole('button', { name: 'Keys' }).focus();
    await press('?');
    desk.mockClear();
    await press('Enter');
    await press('m');
    expect(desk).not.toHaveBeenCalled();
    window.removeEventListener('keydown', desk);
  });
});

describe('the text size keys', () => {
  it('are on every card, with the names each system uses', () => {
    for (const place of Object.values(PLACES)) expect(place.groups).toContain('size');
    expect(GROUPS.size.rows.map((row) => cap(row.codes[0]!, true))).toEqual([['⌘ +', 'Command Plus'], ['⌘ −', 'Command Minus'], ['⌘ 0', 'Command 0']]);
    expect(cap('Mod++', false)).toEqual(['Ctrl +', 'Control Plus']);
  });
});

describe('the card over all waiting papers', () => {
  it('has no heading about the desk, which is not on screen there', () => {
    const titles = PLACES.grid.groups.map((name) => GROUPS[name].title);
    expect(titles.filter((title) => /desk/i.test(title))).toEqual([]);
  });
});
