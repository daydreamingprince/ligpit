import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { search, type SearchAnswer, type SearchOptions, type SearchResult } from '../../lib/ipc';
import { Search } from './Search';

vi.mock('../../lib/ipc', async (original) => ({
  ...(await original<typeof import('../../lib/ipc')>()),
  search: vi.fn(),
  getFile: vi.fn(() => new Promise(() => {})),
}));

const asked = vi.mocked(search);

const hit = (id: number, more: Partial<SearchResult> = {}): SearchResult => ({
  id, path: `Inbox/paper-${id}.pdf`, filename: `paper-${id}.pdf`, shelf: null, year: null, date: null,
  snippet: 'a <mark>mercury</mark> lamp', matchedIn: 'text', nameMatch: false, readingState: 'done', missing: false, ...more,
});
const answer = (results: SearchResult[], more: Partial<SearchAnswer> = {}): SearchAnswer => ({
  total: results.length, groups: { dated: 0, names: 0, words: results.length }, results, correction: null, ...more,
});

const onOpen = vi.fn();
const onClose = vi.fn();
function open() {
  render(<Search recent={[]} last="" onQuery={() => {}} indexing={false} onOpen={onOpen} onClose={onClose} />);
  return screen.getByRole('combobox');
}
const wait = () => act(async () => { await vi.advanceTimersByTimeAsync(500); });
const type = (field: HTMLElement, value: string) => fireEvent.change(field, { target: { value } });

beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
});
afterEach(() => {
  vi.useRealTimers();
});

describe('typing and keys', () => {
  it('still shows the answer and opens with Enter after a space is typed', async () => {
    asked.mockResolvedValue(answer([hit(1)]));
    const field = open();
    type(field, 'mercury');
    type(field, 'mercury ');
    await wait();
    expect(screen.getAllByRole('option')).toHaveLength(1);
    fireEvent.keyDown(field, { key: 'Enter' });
    expect(onOpen).toHaveBeenCalledWith(1);
  });

  it('leaves the keys to the input method while a word is being composed', async () => {
    asked.mockResolvedValue(answer([hit(1), hit(2)]));
    const field = open();
    type(field, 'mercury');
    await wait();
    fireEvent.keyDown(field, { key: 'ArrowDown', isComposing: true });
    fireEvent.keyDown(field, { key: 'Enter', isComposing: true });
    fireEvent.keyDown(field, { key: 'Enter', keyCode: 229 });
    fireEvent.keyDown(field, { key: 'Escape', isComposing: true });
    expect(onOpen).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
    expect(screen.getAllByRole('option')[0]).toHaveAttribute('aria-selected', 'true');
  });
});

describe('search as you type', () => {
  it('keeps the newer answer when an older search answers late', async () => {
    let answerOld: ((value: SearchAnswer) => void) | undefined;
    let answerNew: ((value: SearchAnswer) => void) | undefined;
    asked.mockImplementation((query: string) => new Promise<SearchAnswer>((resolve) => {
      if (query === 'mer') answerOld = resolve;
      else answerNew = resolve;
    }));
    const field = open();
    type(field, 'mer');
    await act(async () => { await vi.advanceTimersByTimeAsync(60); });
    type(field, 'merc');
    await act(async () => { await vi.advanceTimersByTimeAsync(60); });
    await act(async () => {
      answerNew?.(answer([hit(2)]));
      await Promise.resolve();
    });
    expect(screen.getAllByRole('option').map((row) => row.id)).toEqual(['hit-2']);
    await act(async () => {
      answerOld?.(answer([hit(1)]));
      await Promise.resolve();
    });
    expect(screen.getAllByRole('option').map((row) => row.id)).toEqual(['hit-2']);
  });
});

describe('papers that change between two parts', () => {
  it('reads the list again from the start, so no row sits under the wrong heading', async () => {
    const before = [hit(1), hit(2), ...Array.from({ length: 38 }, (_, i) => hit(i + 3))];
    // A third paper with the typed date is filed after the first part was shown.
    let after = false;
    asked.mockImplementation(async (_query: string, options: SearchOptions = {}) => {
      const list = after ? [hit(1), hit(2), hit(99), ...before.slice(2)] : before;
      const dated = after ? 3 : 2;
      const offset = options.offset ?? 0;
      return answer(list.slice(offset, offset + (options.limit ?? 30)), {
        total: list.length, groups: { dated, names: 0, words: list.length - dated },
      });
    });
    const field = open();
    type(field, 'March 2024');
    await wait();
    fireEvent.keyDown(field, { key: 'ArrowDown' });
    fireEvent.keyDown(field, { key: 'ArrowDown' });
    after = true;
    fireEvent.scroll(screen.getByRole('listbox'));
    await wait();
    const dated = within(screen.getByRole('group', { name: 'Dated Mar 2024' })).getAllByRole('option');
    expect(dated.map((row) => row.id)).toEqual(['hit-1', 'hit-2', 'hit-99']);
    // The same paper stays picked, though a row arrived above it.
    expect(document.getElementById('hit-3')).toHaveAttribute('aria-selected', 'true');
    fireEvent.scroll(screen.getByRole('listbox'));
    await wait();
    expect(screen.getAllByRole('option')).toHaveLength(41);
  });
});

describe('the tip about short words', () => {
  it.each([
    ['z', 'With one letter, only file names are searched. Type more.'],
    ['zq', 'Two letters find only a whole word on a page, or part of a file name. Type more.'],
    ['4!', 'Only file names are searched for this. Type more.'],
  ])('is true for “%s”', async (query, tip) => {
    asked.mockResolvedValue(answer([]));
    const field = open();
    type(field, query);
    await wait();
    expect(screen.getByRole('list', { name: 'What to try' })).toHaveTextContent(tip);
  });
});

describe('what a row says', () => {
  it('mentions reading only where the words could not have matched, and a file that is gone', async () => {
    asked.mockResolvedValue(answer([
      hit(1, { matchedIn: 'name', nameMatch: true, snippet: '', readingState: 'waiting' }),
      hit(2, { readingState: 'reading' }),
      hit(3, { matchedIn: 'name', nameMatch: true, snippet: '' }),
      hit(4, { missing: true }),
    ]));
    const field = open();
    type(field, 'paper');
    await wait();
    const rows = screen.getAllByRole('option');
    expect(rows[0]).toHaveTextContent('Not read yet, so only its name can match.');
    for (const row of rows.slice(1)) expect(row).not.toHaveTextContent(/read/i);
    expect(rows[3]).toHaveTextContent('This file is no longer in its folder.');
  });

  it('says under the rows that there are more, until they are all there', async () => {
    const all = Array.from({ length: 35 }, (_, i) => hit(i + 1));
    asked.mockImplementation(async (_query: string, options: SearchOptions = {}) =>
      answer(all.slice(options.offset ?? 0, (options.offset ?? 0) + 30), { total: 35, groups: { dated: 0, names: 0, words: 35 } }));
    const field = open();
    type(field, 'mercury');
    await wait();
    expect(screen.getByText('30 of 35 shown. Scroll for more.')).toBeInTheDocument();
    fireEvent.scroll(screen.getByRole('listbox'));
    await wait();
    expect(screen.getAllByRole('option')).toHaveLength(35);
    expect(screen.queryByText(/Scroll for more/)).toBeNull();
  });
});
