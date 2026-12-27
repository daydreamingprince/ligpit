import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Book, BookPaper, MoneyCore } from './core';
import { MoneyBook } from './MoneyBook';

vi.mock('../desk/PageCanvas', () => ({ PageCanvas: () => null }));

afterEach(cleanup);

const paper = (over: Partial<BookPaper> = {}): BookPaper => ({
  id: 1, date: '2026-12-05', store: 'Which Way', item: 'transfer', type: null, docKind: 'receipt', drawer: 'Receipts',
  totalMinor: '1000', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false, ...over,
});

async function open(book: Partial<Book>, over: Partial<MoneyCore> = {}) {
  const held: Book = { today: '2026-12-23', papers: [], doubles: [], ...book };
  const core: MoneyCore = {
    book: () => Promise.resolve(structuredClone(held)),
    set: vi.fn(async (id, changes) => void Object.assign(held.papers.find((p) => p.id === id)!, changes)),
    undo: vi.fn(async () => {}),
    decide: vi.fn(async () => {}),
    saveCsv: vi.fn(async () => null),
    savePdf: vi.fn(async () => null),
    print: vi.fn(async () => {}),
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
