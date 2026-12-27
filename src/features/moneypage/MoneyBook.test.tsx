import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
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

it('offers no PDF and no printing while the app has neither', async () => {
  vi.spyOn(window, 'print').mockImplementation(() => {});
  await open({ papers: [paper()] });
  expect(screen.getByRole('button', { name: 'Save CSV' })).toBeTruthy();
  expect(screen.queryByRole('button', { name: 'Print' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Save PDF' })).toBeNull();
  // The key is left alone, and nothing is called.
  expect(fireEvent.keyDown(window, { key: 'p', metaKey: true })).toBe(true);
  expect(tauriCore.print).toBeUndefined();
  expect(tauriCore.savePdf).toBeUndefined();
});
