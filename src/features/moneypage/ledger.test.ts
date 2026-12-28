import { describe, expect, it } from 'vitest';
import type { Book, BookPaper } from './core';
import { compare, csvRows, groups, monthBook, monthsUsed } from './ledger';
import { monthSheet, yearSheet, type SheetRow } from './sheet';

let next = 1;
const paper = (over: Partial<BookPaper> = {}): BookPaper => ({
  id: next++, date: '2026-12-05', store: 'Fennel & Rye', item: 'groceries', type: 'Groceries', docKind: 'receipt', drawer: 'Receipts',
  totalMinor: '1000', currency: 'PHP', moneyDirection: 'out', amountNeedsCheck: false, ...over,
});
const book = (papers: BookPaper[], doubles: Book['doubles'] = []): Book => ({ today: '2026-12-23', papers, doubles, problems: [] });
const totals = (b: Book) => monthBook(b, '2026-12', 'out').totals.map((t) => [t.currency, t.minor]);
const text = (rows: SheetRow[]) => JSON.stringify(rows);

describe('adding up', () => {
  it('keeps each currency on its own, with refunds taken off and amounts past 2^53 exact', () => {
    const b = book([
      paper({ totalMinor: '922337203685477580' }), paper({ totalMinor: '7' }), paper({ totalMinor: '-5' }),
      paper({ currency: 'JPY', totalMinor: '12800' }), paper({ currency: 'KWD', totalMinor: '1250' }),
    ]);
    expect(totals(b)).toEqual([['PHP', 922337203685477582n], ['JPY', 12800n], ['KWD', 1250n]]);
    const said = text(monthSheet(b, '2026-12', 'out', 'list', false));
    expect(said).toContain('¥12,800');
    expect(said).toContain('KWD 1.250');
    expect(said).toContain('₱9,223,372,036,854,775.82');
  });

  it('counts nothing it does not know, and says which', () => {
    const b = book([
      paper(), paper({ totalMinor: null, currency: null }), paper({ currency: null }),
      paper({ amountNeedsCheck: true }), paper({ date: null }), paper({ moneyDirection: 'notPayment' }),
    ]);
    expect(totals(b)).toEqual([['PHP', 1000n]]);
    expect(monthBook(b, '2026-12', 'out').waiting).toHaveLength(4);
    expect(text(monthSheet(b, '2026-12', 'out', 'list', false))).toContain('4 papers are not counted');
  });

  it('keeps a paper with no direction on both sides, counted in neither', () => {
    const b = book([paper(), paper({ moneyDirection: null, store: 'Which Way' }), paper({ moneyDirection: null, date: '2026-11-02', totalMinor: null })]);
    for (const way of ['out', 'in'] as const) {
      const of = monthBook(b, '2026-12', way);
      expect(of.waiting.map((p) => p.store)).toEqual(['Which Way']);
      expect(of.totals.map((t) => t.minor)).toEqual(way === 'out' ? [1000n] : []);
      const said = text(monthSheet(b, '2026-12', way, 'list', false));
      expect(said).toContain('1 paper is not counted');
      expect(said).toContain('Out or in not known');
      expect(csvRows(of).at(-1)!.slice(-2)).toEqual(['no', 'money out or in not known']);
    }
    expect(text(yearSheet(b, '2026', 'in', false))).toContain('2 papers are not counted');
    // Its month can be reached from an empty one.
    expect(monthsUsed(b, 'in')).toEqual(['2026-11', '2026-12']);
  });

  it('counts a possible double each time until the person answers, then once', () => {
    const [bill, receipt] = [paper(), paper()];
    const ids = [bill.id, receipt.id];
    const asked = book([bill, receipt], [{ ids, countId: receipt.id, reason: '', decision: null }]);
    expect(totals(asked)).toEqual([['PHP', 2000n]]);
    expect(monthBook(asked, '2026-12', 'out').totals[0]!.doubtful).toBe(true);
    const same = book([bill, receipt], [{ ids, countId: receipt.id, reason: '', decision: 'same' }]);
    expect(totals(same)).toEqual([['PHP', 1000n]]);
    expect(monthBook(same, '2026-12', 'out').folded.get(receipt.id)).toEqual([bill]);
  });

  it('keeps every line when a shared paper is in a same group and an open group, and the CSV counts to the page total', () => {
    const original = paper({ id: 501, store: 'Bayani Power', totalMinor: '125000' });
    const copy = paper({ id: 502, store: 'Bayani Power', totalMinor: '125000' });
    const payment = paper({ id: 503, store: 'Bayani Power', totalMinor: '125000', date: '2026-12-06' });
    const b = book([original, copy, payment], [
      { ids: [original.id, copy.id], countId: original.id, reason: 'Made from the same paper.', decision: 'same' },
      { ids: [original.id, payment.id], countId: original.id, reason: 'Same amount and reference 123456.', decision: null },
    ]);
    const of = monthBook(b, '2026-12', 'out');
    expect(of.lines.map((p) => p.id)).toEqual([original.id, payment.id]);
    expect(of.folded.get(original.id)?.map((p) => p.id)).toEqual([copy.id]);
    expect(of.doubles.map((d) => d.ids)).toEqual([[original.id, payment.id]]);
    const rows = csvRows(of);
    expect(rows).toHaveLength(4);
    expect(rows.slice(1).map((row) => [row[1], row[4], row[6], row[7]])).toEqual([
      ['Bayani Power', '1250.00', 'yes', 'may be the same payment as another line'],
      ['Bayani Power', '1250.00', 'no', 'same payment as the line above'],
      ['Bayani Power', '1250.00', 'yes', 'may be the same payment as another line'],
    ]);
    const csvSum = rows.slice(1).filter((row) => row[6] === 'yes').reduce((sum, row) => sum + BigInt(row[4]!.replace('.', '')), 0n);
    expect(csvSum).toBe(of.totals[0]!.minor);
    expect(of.totals.map((t) => [t.currency, t.minor])).toEqual([['PHP', 250000n]]);
  });

  it('lets another paper stand for the payment when the chosen one has no amount', () => {
    const [bill, receipt] = [paper(), paper({ totalMinor: null })];
    const b = book([bill, receipt], [{ ids: [bill.id, receipt.id], countId: receipt.id, reason: '', decision: 'same' }]);
    expect(totals(b)).toEqual([['PHP', 1000n]]);
    expect(monthBook(b, '2026-12', 'out').waiting).toEqual([]);
  });

  it('lists every paper of a one-payment group with no countable paper in waiting and CSV', () => {
    const noAmount = paper({ id: 301, date: '2026-12-05', store: 'Unreadable Amount', totalMinor: null });
    const unsure = paper({ id: 302, date: '2026-12-06', store: 'Unsure Amount', amountNeedsCheck: true });
    const b = book([noAmount, unsure], [{ ids: [noAmount.id, unsure.id], countId: unsure.id, reason: 'Same shop.', decision: 'same' }]);
    const of = monthBook(b, '2026-12', 'out');
    expect(of.lines).toEqual([]);
    expect(of.waiting.map((p) => p.id)).toEqual([noAmount.id, unsure.id]);
    expect(csvRows(of).slice(1).map((row) => [row[1], row[6], row[7]])).toEqual([
      ['Unreadable Amount', 'no', 'no amount'],
      ['Unsure Amount', 'no', 'amount not checked'],
    ]);
    const said = text(monthSheet(b, '2026-12', 'out', 'list', false));
    expect(said).toContain('2 papers are not counted');
    expect(said).toContain('Unreadable Amount');
    expect(said).toContain('Unsure Amount');
  });

  it('does not count a paper folded into a dated one as undated in the year', () => {
    const dated = paper({ id: 401, date: '2026-12-05', store: 'Dated Shop' });
    const undated = paper({ id: 402, date: null, store: 'Undated Copy' });
    const b = book([dated, undated], [{ ids: [dated.id, undated.id], countId: undated.id, reason: 'Same shop.', decision: 'same' }]);
    expect(totals(b)).toEqual([['PHP', 1000n]]);
    const year = text(yearSheet(b, '2026', 'out', false));
    expect(year).not.toContain('no date, so no month');
    const onlyUndated = book([paper({ id: 403, date: null })]);
    expect(text(yearSheet(onlyUndated, '2026', 'out', false))).toContain('1 paper has no date, so no month.');
  });

  it('sorts drawers and shops by size and compares with the month before', () => {
    const b = book([paper(), paper({ drawer: 'Bills', totalMinor: '5000', store: 'Hilltop' }), paper({ date: '2026-11-05', totalMinor: '9000' })]);
    expect(groups(monthBook(b, '2026-12', 'out').lines, 'drawer')[0]!.groups.map((g) => g.label)).toEqual(['Bills', 'Receipts']);
    expect(compare(b, '2026-12', 'out').changes).toEqual([{ currency: 'PHP', now: 6000n, before: 9000n }]);
    expect(text(monthSheet(b, '2026-12', 'out', 'list', false))).toContain('₱30.00 less than November’s ₱90.00.');
  });

  it('says no amount anywhere when covered', () => {
    const b = book([paper({ totalMinor: '123456' }), paper({ date: '2026-11-05', totalMinor: '9000' }), paper({ currency: null, totalMinor: '7700' })]);
    for (const rows of [monthSheet(b, '2026-12', 'out', 'list', true), monthSheet(b, '2026-12', 'out', 'shop', true), yearSheet(b, '2026', 'out', true)]) {
      expect(text(rows)).not.toMatch(/1,234|90\.00|77\.00|more than|less than/);
    }
  });

  it('gives the core the rows of a CSV, names as written and amounts exact, for the core to make safe', () => {
    const b = book([
      paper({ store: '=1+1', totalMinor: '-500' }), paper({ store: 'Rye, "old" shop', currency: 'JPY', totalMinor: '300' }),
      paper({ store: '@mart', totalMinor: null }),
    ]);
    expect(csvRows(monthBook(b, '2026-12', 'out'))).toEqual([
      ['Date', 'Shop', 'What', 'Drawer', 'Amount', 'Currency', 'Counted', 'Why not'],
      ['2026-12-05', '=1+1', 'groceries', 'Receipts', '-5.00', 'PHP', 'yes', ''],
      ['2026-12-05', 'Rye, "old" shop', 'groceries', 'Receipts', '300', 'JPY', 'yes', ''],
      ['2026-12-05', '@mart', 'groceries', 'Receipts', '', 'PHP', 'no', 'no amount'],
    ]);
  });

  it('adds up the twelve invented Philippine photo receipts and writes exact waiting and CSV rows', () => {
    const photo = (id: number, date: string, store: string, over: Partial<BookPaper> = {}): BookPaper =>
      paper({ id, date, store, item: null, type: null, docKind: 'receipt', drawer: 'Receipts', places: 2, ...over });
    const b = book([
      photo(1, '2026-11-03', 'Datu Hardware and Building Supplies', { totalMinor: '57120' }),
      photo(2, '2026-11-04', 'Casa Bueno Supermarket', { totalMinor: '55000', amountNeedsCheck: true }),
      photo(7, '2026-11-05', 'Bayanihan Electric Cooperative', { totalMinor: '284500', docKind: 'bill', drawer: 'Bills', item: 'electricity' }),
      photo(8, '2026-11-06', 'Tagumpay Water District', { totalMinor: '68550', docKind: 'bill', drawer: 'Bills', item: 'water' }),
      photo(3, '2026-11-07', 'Sampaguita Kitchen and Grill', { totalMinor: '102960' }),
      photo(4, '2026-11-09', 'Stella Maris Pharmacy', { totalMinor: '31920' }),
      photo(5, '2026-11-11', 'Alon Polaris Fuel Station', { totalMinor: '72500' }),
      photo(6, '2026-11-13', 'Bayanihan Printing and Signs', { totalMinor: '235000' }),
      photo(9, '2026-11-15', 'BayanWallet', { totalMinor: '125000' }),
      photo(10, '2026-11-17', 'Kapehan ni Maria', { totalMinor: '24000' }),
      photo(11, '2026-11-19', "Mang Bino's Carinderia", { totalMinor: '20000' }),
      photo(12, '2026-11-22', "Aling Nena's Laundry Shop", { totalMinor: '19500', currency: null }),
    ]);
    const of = monthBook(b, '2026-11', 'out');
    expect(of.lines.map((p) => p.id)).toEqual([1, 7, 8, 3, 4, 5, 6, 9, 10, 11]);
    expect(of.totals).toEqual([{ currency: 'PHP', minor: 1021550n, count: 10, doubtful: false }]);
    expect(of.waiting.map((p) => [p.id, p.store, p.currency, p.totalMinor])).toEqual([
      [2, 'Casa Bueno Supermarket', 'PHP', '55000'],
      [12, "Aling Nena's Laundry Shop", null, '19500'],
    ]);
    const rows = csvRows(of);
    expect(rows).toEqual([
      ['Date', 'Shop', 'What', 'Drawer', 'Amount', 'Currency', 'Counted', 'Why not'],
      ['2026-11-03', 'Datu Hardware and Building Supplies', '', 'Receipts', '571.20', 'PHP', 'yes', ''],
      ['2026-11-05', 'Bayanihan Electric Cooperative', 'electricity', 'Bills', '2845.00', 'PHP', 'yes', ''],
      ['2026-11-06', 'Tagumpay Water District', 'water', 'Bills', '685.50', 'PHP', 'yes', ''],
      ['2026-11-07', 'Sampaguita Kitchen and Grill', '', 'Receipts', '1029.60', 'PHP', 'yes', ''],
      ['2026-11-09', 'Stella Maris Pharmacy', '', 'Receipts', '319.20', 'PHP', 'yes', ''],
      ['2026-11-11', 'Alon Polaris Fuel Station', '', 'Receipts', '725.00', 'PHP', 'yes', ''],
      ['2026-11-13', 'Bayanihan Printing and Signs', '', 'Receipts', '2350.00', 'PHP', 'yes', ''],
      ['2026-11-15', 'BayanWallet', '', 'Receipts', '1250.00', 'PHP', 'yes', ''],
      ['2026-11-17', 'Kapehan ni Maria', '', 'Receipts', '240.00', 'PHP', 'yes', ''],
      ['2026-11-19', "Mang Bino's Carinderia", '', 'Receipts', '200.00', 'PHP', 'yes', ''],
      ['2026-11-04', 'Casa Bueno Supermarket', '', 'Receipts', '550.00', 'PHP', 'no', 'amount not checked'],
      ['2026-11-22', "Aling Nena's Laundry Shop", '', 'Receipts', '195.00', '', 'no', 'no currency'],
    ]);
    const csvSum = rows.slice(1).filter((row) => row[6] === 'yes').reduce((sum, row) => sum + BigInt(row[4]!.replace('.', '')), 0n);
    expect(csvSum).toBe(1021550n);
    const said = text(monthSheet(b, '2026-11', 'out', 'list', false));
    expect(said).toContain('₱10,215.50');
    expect(said).toContain('2 papers are not counted');
    expect(said).toContain('Amount hard to read');
    expect(said).toContain('No currency');
  });
});
