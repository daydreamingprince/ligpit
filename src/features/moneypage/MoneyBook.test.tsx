import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { MoneySetChanges } from '../../lib/ipc';
import { tauriCore, type Book, type BookPaper, type MoneyCore } from './core';
import { MoneyBook } from './MoneyBook';

vi.mock('../desk/PageCanvas', () => ({ PageCanvas: () => null }));

afterEach(cleanup);

const paper = (over: Partial<BookPaper> = {}): BookPaper => ({
  id: 1, date: '2026-12-05', store: 'Which Way', item: 'transfer', type: null, docKind: 'receipt', drawer: 'Receipts',
  totalMinor: '1000', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false, ...over,
});

async function open(book: Partial<Book>, over: Partial<MoneyCore> = {}) {
  const held: Book = { today: '2026-12-23', papers: [], doubles: [], problems: [], ...book };
  const core: MoneyCore = {
    book: () => Promise.resolve(structuredClone(held)),
    set: vi.fn(async (id, changes) => void Object.assign(held.papers.find((p) => p.id === id)!, changes)),
    undo: vi.fn(async () => {}),
    decide: vi.fn(async () => {}),
    saveCsv: vi.fn(async () => null),
    ...over,
  };
  await act(async () => void render(<MoneyBook core={core} onLook={() => {}} onBack={() => {}} />));
  return core;
}

const click = (name: string | RegExp) => act(async () => void fireEvent.click(screen.getByRole('button', { name })));

describe('a paper with no direction', () => {
  it('asks whether it was paid or received, and saves the answer', async () => {
    const core = await open({ papers: [paper({ moneyDirection: null })] });
    await click(/Settle them one by one/);
    await click('I was paid');
    expect(core.set).toHaveBeenCalledWith(1, { moneyDirection: 'in' });
  });

  it('says when Money in is saved for new papers from that name', async () => {
    const held: Book = {
      today: '2026-12-23', papers: [paper({ moneyDirection: null })], doubles: [], problems: [],
    };
    const core = await open(
      {},
      {
        book: () => Promise.resolve(structuredClone(held)),
        set: vi.fn(async (id: number, changes: MoneySetChanges) => {
          Object.assign(held.papers.find((row) => row.id === id)!, changes);
          return { docKind: 'receipt', money: null, directionSaved: { direction: 'in', name: 'Which Way' } };
        }),
      },
    );
    await click(/Settle them one by one/);
    await click('I was paid');
    expect(core.set).toHaveBeenCalledWith(1, { moneyDirection: 'in' });
    expect(screen.getByText('Money in saved. New papers from Which Way will start this way.')).toBeTruthy();
  });

  it('does not say it is counted while something else is missing', async () => {
    await open({ papers: [paper({ moneyDirection: null, totalMinor: null })] });
    await click(/Settle them one by one/);
    await click('I paid this');
    expect(screen.queryByText('Which Way is counted.')).toBeNull();
    expect(screen.getByText('Which Way is saved. It is not counted yet.')).toBeTruthy();
  });
});

describe('papers that could not be read', () => {
  const problems = [{ id: 7, name: 'torn.png', reason: 'damaged' as const }, { id: 8, name: 'later.pdf', reason: 'newer' as const }];

  it('says how many and which, beside totals that are not complete', async () => {
    const core = await open({ papers: [paper()], problems });
    const receipt = screen.getByRole('article', { name: /Spending/ });
    expect(receipt.textContent).toContain('Not complete: 2 papers couldn’t be read.');
    expect(receipt.textContent).toContain('torn.png: its saved amount is damaged.');
    expect(receipt.textContent).toContain('later.pdf: saved by a newer Ligpit. Update Ligpit to count it.');
    expect(screen.getByRole('region', { name: '2 papers couldn’t be read' })).toBeTruthy();
    await click('Save CSV');
    expect(vi.mocked(core.saveCsv).mock.calls[0]![1].slice(-2)).toEqual([
      ['', '', 'torn.png', '', '', '', 'no', 'couldn’t be read'],
      ['', '', 'later.pdf', '', '', '', 'no', 'couldn’t be read'],
    ]);
  });

  it('says so in the year too, and does not call a folder of unreadable papers empty', async () => {
    await open({ problems });
    const receipt = () => screen.getByRole('article', { name: /Spending/ }).textContent;
    expect(receipt()).toContain('Not complete: 2 papers couldn’t be read.');
    expect(receipt()).not.toContain('Nothing to print yet.');
    await click('Year');
    expect(receipt()).toContain('Not complete: 2 papers couldn’t be read.');
  });

  it('tells of a lost answer about doubles without calling a paper unread', async () => {
    await open({ papers: [paper()], problems: [{ id: null, name: 'ab.json', reason: 'damaged' }] });
    expect(screen.getByText('A saved answer about two payments couldn’t be read. Ligpit may ask you again.')).toBeTruthy();
    expect(screen.getByRole('article', { name: /Spending/ }).textContent).not.toContain('Not complete');
  });
});

describe('printing', () => {
  it('offers Print and still no Save PDF when the core can print', async () => {
    const print = vi.fn(async () => {});
    await open({ papers: [paper()] }, { print });
    expect(screen.getByRole('button', { name: 'Print' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Save CSV' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Save PDF' })).toBeNull();
    await click('Print');
    expect(print).toHaveBeenCalledTimes(1);
    expect(tauriCore.savePdf).toBeUndefined();
  });

  it('offers neither when a core has neither, and leaves the key alone', async () => {
    await open({ papers: [paper()] });
    expect(screen.getByRole('button', { name: 'Save CSV' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Print' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Save PDF' })).toBeNull();
    expect(fireEvent.keyDown(window, { key: 'p', metaKey: true })).toBe(true);
  });

  it('prints with Cmd or Ctrl and P, unless the amounts are covered', async () => {
    const print = vi.fn(async () => {});
    await open({ papers: [paper()] }, { print });
    expect(fireEvent.keyDown(document.body, { key: 'p', metaKey: true })).toBe(false);
    expect(fireEvent.keyDown(document.body, { key: 'p', ctrlKey: true })).toBe(false);
    expect(print).toHaveBeenCalledTimes(2);
    await click(/Cover amounts/);
    expect(fireEvent.keyDown(document.body, { key: 'p', metaKey: true })).toBe(false);
    expect(print).toHaveBeenCalledTimes(2);
    expect(screen.getByText('Uncover the amounts first. A printed copy shows them.')).toBeTruthy();
  });

  it('says when printing fails', async () => {
    const print = vi.fn(async () => Promise.reject(new Error('no printer')));
    await open({ papers: [paper()] }, { print });
    await click('Print');
    expect(await screen.findByText('The receipt couldn’t be printed. Try again.')).toBeTruthy();
  });
});

describe('an amount saved with other decimal places than its currency has', () => {
  // The record keeps 12.50 when the currency becomes yen, which has no cents, and marks it to be checked.
  const odd = () => paper({ totalMinor: '1250', places: 2, currency: 'JPY', amountNeedsCheck: true });

  it('is shown as saved, never a hundred times larger', async () => {
    const core = await open({ papers: [odd()] });
    expect(document.body.textContent).not.toContain('1,250');
    expect(screen.getByRole('article', { name: /Spending/ }).textContent).toContain('JPY 12.50');
    await click(/Settle them one by one/);
    expect(screen.getByRole('textbox', { name: 'Amount' })).toHaveProperty('value', '12.50');
    await click('That’s right');
    expect(core.set).not.toHaveBeenCalled();
    await click('Save CSV');
    expect(vi.mocked(core.saveCsv).mock.calls[0]![1][1]![4]).toBe('12.50');
  });

  it('keeps a true whole amount when confirmed', async () => {
    const core = await open({ papers: [{ ...odd(), totalMinor: '1200' }] });
    await click(/Settle them one by one/);
    await click('That’s right');
    expect(core.set).toHaveBeenCalledWith(1, { totalMinor: '12', currency: 'JPY' });
  });
});

it('lists every paper in a one-payment group with no countable paper in waiting and CSV', async () => {
  const core = await open({
    papers: [
      paper({ id: 1, store: 'Unreadable Amount', totalMinor: null }),
      paper({ id: 2, store: 'Unsure Amount', amountNeedsCheck: true }),
    ],
    doubles: [{ ids: [1, 2], countId: 2, reason: 'Same shop.', decision: 'same' }],
  });
  const waiting = screen.getByRole('region', { name: '2 papers are not counted' });
  expect(within(waiting).getAllByRole('listitem')).toHaveLength(2);
  expect(waiting.textContent).toContain('Unreadable Amount');
  expect(waiting.textContent).toContain('Unsure Amount');
  await click('Save CSV');
  expect(vi.mocked(core.saveCsv).mock.calls[0]![1].slice(1).map((row) => [row[1], row[6], row[7]])).toEqual([
    ['Unreadable Amount', 'no', 'no amount'],
    ['Unsure Amount', 'no', 'amount not checked'],
  ]);
});

it('marks in the CSV the payments that may be counted twice', async () => {
  const core = await open({
    papers: [paper(), paper({ id: 2 })],
    doubles: [{ ids: [1, 2], countId: 2, reason: 'Same shop.', decision: null }],
  });
  await click('Year');
  await click('Save CSV');
  expect(vi.mocked(core.saveCsv).mock.calls[0]![1].slice(1).map((row) => row.slice(6))).toEqual([
    ['yes', 'may be the same payment as another line'],
    ['yes', 'may be the same payment as another line'],
  ]);
});

it('shows two questions that share the same countable paper', async () => {
  await open({
    papers: [
      paper({ id: 1, store: 'Corner Shop', totalMinor: '1000' }),
      paper({ id: 2, store: 'Corner Shop', totalMinor: '1000' }),
      paper({ id: 3, store: 'Hilltop', totalMinor: '2000' }),
    ],
    doubles: [
      { ids: [1, 2], countId: 1, reason: 'Made from the same paper, but the amount is different.', decision: null },
      { ids: [1, 3], countId: 1, reason: 'Same amount and reference 7777.', decision: null },
    ],
  });
  const questions = screen.getAllByRole('article', { name: 'Is this one payment?' });
  expect(questions).toHaveLength(2);
  expect(questions.map((question) => question.textContent)).toEqual([
    expect.stringContaining('Made from the same paper, but the amount is different.'),
    expect.stringContaining('Same amount and reference 7777.'),
  ]);
});

it('shows the same total on the receipt, in the CSV and on the year’s month line', async () => {
  const original = paper({ id: 1, store: 'Corner Shop', totalMinor: '125000', date: '2026-12-05' });
  const copy = paper({ id: 2, store: 'Corner Shop', totalMinor: '125000', date: '2026-12-05' });
  const bill = paper({ id: 3, store: 'Hilltop', totalMinor: '50000', date: '2026-12-07' });
  const second = paper({ id: 4, store: 'Hilltop', totalMinor: '50000', date: '2026-12-08' });
  const core = await open({
    papers: [original, copy, bill, second],
    doubles: [
      { ids: [1, 2], countId: 1, reason: 'Made from the same paper.', decision: 'same' },
      { ids: [4, 3], countId: 4, reason: 'Made from the same paper, but the amount is different.', decision: null },
    ],
  });
  const totalOf = (article: HTMLElement, label: string) =>
    [...article.querySelectorAll('.mp-total')].find((row) => row.firstElementChild?.textContent === label)?.lastElementChild?.textContent ?? null;
  const countedSum = (rows: string[][]) =>
    rows.slice(1).filter((row) => row[6] === 'yes').reduce((sum, row) => sum + BigInt(row[4]!.replace('.', '')), 0n);

  const month = screen.getByRole('article', { name: 'Spending, December 2026' });
  expect(month.textContent).toContain('One payment, 2 papers');
  expect(totalOf(month, 'TOTAL PHP *')).toBe('₱2,250.00');

  await click('Save CSV');
  const monthCsv = vi.mocked(core.saveCsv).mock.calls[0]![1];
  expect(monthCsv.slice(1).map((row) => [row[1], row[4], row[6], row[7]])).toEqual([
    ['Corner Shop', '1250.00', 'yes', ''],
    ['Corner Shop', '1250.00', 'no', 'same payment as the line above'],
    ['Hilltop', '500.00', 'yes', 'may be the same payment as another line'],
    ['Hilltop', '500.00', 'yes', 'may be the same payment as another line'],
  ]);
  expect(countedSum(monthCsv)).toBe(225000n);

  await click('Year');
  const year = screen.getByRole('article', { name: 'Spending, 2026' });
  const december = within(year).getByRole('button', { name: /December, .*₱2,250\.00 \*/ });
  expect(december.textContent).toContain('₱2,250.00 *');
  expect(totalOf(year, '2026 PHP *')).toBe('₱2,250.00');

  await click('Save CSV');
  const yearCsv = vi.mocked(core.saveCsv).mock.calls[1]![1];
  expect(countedSum(yearCsv)).toBe(225000n);
  expect(yearCsv.slice(1).map((row) => [row[1], row[4], row[6], row[7]])).toEqual(monthCsv.slice(1).map((row) => [row[1], row[4], row[6], row[7]]));
});
