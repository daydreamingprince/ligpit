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

describe('a long month', () => {
  const shape = (rows: SheetRow[]): string[] => rows.map((r) => {
    if (r.kind === 'total') return `total:${r.label}=${r.amount}`;
    if (r.kind === 'note') return `note:${r.text}`;
    if (r.kind === 'title') return `title:${r.left}`;
    if (r.kind === 'paper') return `paper:${r.paper}`;
    if (r.kind === 'head') return `head:${r.text}`;
    if (r.kind === 'group') return `group:${r.key}`;
    if (r.kind === 'month') return `month:${r.month}`;
    return 'rule';
  });
  const dated = (count: number, over: Partial<BookPaper> = {}) =>
    Array.from({ length: count }, (_, i) => paper({
      id: 100 + i, date: `2026-12-${String(i + 1).padStart(2, '0')}`, store: `Shop ${i + 1}`, totalMinor: '1000', ...over,
    }));

  it('keeps a short month of six lines as today, with its comparison at the end', () => {
    const b = book([...dated(6), paper({ id: 200, date: '2026-11-05', store: 'Earlier Shop', totalMinor: '2000' })]);
    const rows = monthSheet(b, '2026-12', 'out', 'list', false);
    expect(shape(rows).slice(0, 4)).toEqual([
      'head:Spending · December 2026',
      'head:From papers you filed. Nothing else.',
      'rule',
      'paper:100',
    ]);
    expect(shape(rows)).not.toContain('note:6 papers counted.');
    const lastPaper = rows.map((r) => r.kind).lastIndexOf('paper');
    const firstTotal = shape(rows).findIndex((s) => s.startsWith('total:TOTAL'));
    const compare = shape(rows).indexOf('title:Compared with November');
    expect(firstTotal).toBeGreaterThan(lastPaper);
    expect(compare).toBeGreaterThan(firstTotal);
    expect(shape(rows).filter((s) => s === 'title:Compared with November')).toHaveLength(1);
    expect(rows[compare + 1]).toMatchObject({ kind: 'note', text: 'PHP: ₱40.00 more than November’s ₱20.00.' });
    expect(rows.at(-1)).toEqual({ kind: 'total', label: 'Ligpit', amount: '0.00' });
  });

  it('prints the total, count and comparison at the top of seven lines, once', () => {
    const rows = monthSheet(book(dated(7)), '2026-12', 'out', 'list', false);
    expect(shape(rows).slice(0, 10)).toEqual([
      'head:Spending · December 2026',
      'head:From papers you filed. Nothing else.',
      'rule',
      'total:TOTAL PHP=₱70.00',
      'note:7 papers counted.',
      'rule',
      'title:Compared with November',
      'note:No counted papers in November.',
      'rule',
      'paper:100',
    ]);
    expect(shape(rows).filter((s) => s === 'title:Compared with November')).toHaveLength(1);
    expect(shape(rows).filter((s) => s === 'note:No counted papers in November.')).toHaveLength(1);
    expect(shape(rows).filter((s) => s === 'total:TOTAL PHP=₱70.00')).toHaveLength(2);
    const lastPaper = rows.map((r) => r.kind).lastIndexOf('paper');
    expect(shape(rows).slice(lastPaper + 1)).toEqual([
      'rule',
      'total:TOTAL PHP=₱70.00',
      'rule',
      'head:Made from 7 papers in your folder.',
      'total:Ligpit=0.00',
    ]);
  });

  it('counts folded copies and waiters so the count agrees with Made from', () => {
    const lines = dated(7);
    const chosen = lines[0]!;
    const copies = [201, 202].map((id, i) => paper({ id, date: `2026-12-0${i + 2}`, store: chosen.store, totalMinor: '1000' }));
    const waiting = [
      paper({ id: 301, date: '2026-12-09', store: 'No Amount Shop', totalMinor: null }),
      paper({ id: 302, date: '2026-12-10', store: 'No Currency Shop', currency: null }),
    ];
    const b: Book = {
      ...book([...lines, ...copies, ...waiting], [{ ids: [chosen.id, ...copies.map((p) => p.id)], countId: chosen.id, reason: 'One payment.', decision: 'same' }]),
      problems: [{ id: 900, name: 'torn.png', reason: 'damaged' }],
    };
    const rows = monthSheet(b, '2026-12', 'out', 'list', false);
    const notes = rows.flatMap((r) => (r.kind === 'note' ? [r.text] : []));
    const counted = notes.find((t) => / papers counted/.test(t))!;
    const match = /^([\d,]+) papers counted(?:, ([\d,]+) not counted)?\.$/.exec(counted);
    expect(match).not.toBeNull();
    const count = Number(match![1]!.replaceAll(',', ''));
    const notCounted = Number((match![2] ?? '0').replaceAll(',', ''));
    const made = rows.find((r): r is Extract<SheetRow, { kind: 'head' }> => r.kind === 'head' && r.text.startsWith('Made from'));
    expect(made).toBeTruthy();
    const madeCount = Number(/^Made from ([\d,]+) papers? in your folder\.$/.exec(made!.text)![1]!.replaceAll(',', ''));
    expect(count).toBe(9);
    expect(notCounted).toBe(2);
    expect(count + notCounted).toBe(madeCount);
    expect(made!.text).toBe('Made from 11 papers in your folder.');
    const folded = rows.find((r) => r.kind === 'paper' && r.paper === chosen.id);
    expect(folded?.kind === 'paper' ? folded.under : '').toContain('One payment, 3 papers');
    const firstTotal = rows.findIndex((r) => r.kind === 'total' && r.label === 'TOTAL PHP');
    expect(shape(rows).slice(0, firstTotal)).toEqual([
      'head:Spending · December 2026',
      'head:From papers you filed. Nothing else.',
      'rule',
      'note:Not complete: 1 paper couldn’t be read.',
    ]);
    expect(rows[firstTotal + 1]).toEqual({ kind: 'note', text: '9 papers counted, 2 not counted.' });
    expect(rows.filter((r) => r.kind === 'note' && r.text === 'Not complete: 1 paper couldn’t be read.')).toHaveLength(2);
    const lastMain = rows.map((r, i) => (r.kind === 'paper' && r.paper <= 106 ? i : -1)).reduce((a, b) => Math.max(a, b));
    expect(rows[lastMain + 1]).toEqual({ kind: 'rule' });
    expect(rows[lastMain + 2]).toEqual({ kind: 'total', label: 'TOTAL PHP', amount: '₱70.00' });
    const waitingAt = rows.findIndex((r) => r.kind === 'title' && r.left === '2 papers are not counted');
    expect(waitingAt).toBeGreaterThan(lastMain);
    expect(rows.some((r) => r.kind === 'paper' && r.paper === 301)).toBe(true);
    expect(rows.some((r) => r.kind === 'paper' && r.paper === 302)).toBe(true);
    const unreadAt = rows.findIndex((r) => r.kind === 'title' && r.left === '1 paper couldn’t be read');
    expect(unreadAt).toBeGreaterThan(waitingAt);
    expect(rows.indexOf(made!)).toBeGreaterThan(unreadAt);
  });

  it('shows two currencies and a doubtful total with their notes at the top', () => {
    const php = dated(5);
    const usd = Array.from({ length: 2 }, (_, i) => paper({
      id: 120 + i, date: `2026-12-0${i + 6}`, store: `Dollar Shop ${i + 1}`, totalMinor: '500', currency: 'USD',
    }));
    const b = book(
      [...php, ...usd, paper({ id: 200, date: '2026-11-05', store: 'Old Dollar Shop', totalMinor: '300', currency: 'USD' })],
      [{ ids: [php[0]!.id, php[1]!.id], countId: php[0]!.id, reason: 'Same payment.', decision: null }],
    );
    const rows = monthSheet(b, '2026-12', 'out', 'list', false);
    const firstPaper = rows.findIndex((r) => r.kind === 'paper');
    expect(shape(rows).slice(0, firstPaper)).toEqual([
      'head:Spending · December 2026',
      'head:From papers you filed. Nothing else.',
      'rule',
      'total:TOTAL PHP *=₱50.00',
      'total:TOTAL USD=$10.00',
      'note:* A payment may be in this twice. It is counted each time until you answer.',
      'note:Currencies are never added together.',
      'note:7 papers counted.',
      'rule',
      'title:Compared with November',
      'note:PHP: ₱50.00. Nothing in November.',
      'note:USD: $7.00 more than November’s $3.00.',
      'rule',
    ]);
    expect(shape(rows).filter((s) => s.startsWith('total:TOTAL'))).toHaveLength(4);
    expect(shape(rows).filter((s) => s === 'title:Compared with November')).toHaveLength(1);
    expect(shape(rows).filter((s) => s === 'note:* A payment may be in this twice. It is counted each time until you answer.')).toHaveLength(2);
    expect(shape(rows).filter((s) => s === 'note:Currencies are never added together.')).toHaveLength(2);
    expect(rows.at(-1)).toEqual({ kind: 'total', label: 'Ligpit', amount: '0.00' });
  });

  it('covers the top lines and tells neither more nor less', () => {
    const b = book([...dated(7, { totalMinor: '123456' }), paper({ id: 200, date: '2026-11-05', store: 'Earlier Shop', totalMinor: '900' })]);
    const rows = monthSheet(b, '2026-12', 'out', 'list', true);
    const firstPaper = rows.findIndex((r) => r.kind === 'paper');
    const top = rows.slice(0, firstPaper);
    expect(top.filter((r) => r.kind === 'total' && r.label !== 'Ligpit')).toEqual([
      { kind: 'total', label: 'TOTAL PHP', amount: '•••' },
    ]);
    expect(top).toContainEqual({ kind: 'note', text: '7 papers counted.' });
    expect(top).toContainEqual({ kind: 'note', text: 'PHP: •••' });
    expect(text(rows)).not.toContain('₱');
    expect(text(rows)).not.toMatch(/more than|less than/);
    expect(rows.filter((r) => r.kind === 'total' && r.label !== 'Ligpit').every((r) => r.kind === 'total' && r.amount === '•••')).toBe(true);
    expect(rows.filter((r) => r.kind === 'title' && r.left === 'Compared with November')).toHaveLength(1);
  });

  it('keeps six shop groups short and moves the top block above seven groups', () => {
    const shops = ['Alon', 'Basa', 'Casa', 'Datu', 'Ester', 'Faro'];
    const withShops = (labels: string[]) => book(labels.map((store, i) => paper({
      id: 100 + i, date: `2026-12-${String(i + 1).padStart(2, '0')}`, store, totalMinor: '1000',
    })));
    const short = monthSheet(withShops([...shops, shops[0]!]), '2026-12', 'out', 'shop', false);
    expect(shape(short)[3]).toBe('title:By shop');
    expect(shape(short)).not.toContain('note:7 papers counted.');
    const shortLastGroup = short.map((r) => r.kind).lastIndexOf('group');
    expect(shape(short).findIndex((s) => s.startsWith('total:TOTAL'))).toBeGreaterThan(shortLastGroup);
    expect(shape(short).indexOf('title:Compared with November')).toBeGreaterThan(shortLastGroup);
    expect(short.filter((r) => r.kind === 'group')).toHaveLength(6);

    const long = monthSheet(withShops([...shops, 'Ginto']), '2026-12', 'out', 'shop', false);
    expect(shape(long).slice(0, 10)).toEqual([
      'head:Spending · December 2026',
      'head:From papers you filed. Nothing else.',
      'rule',
      'total:TOTAL PHP=₱70.00',
      'note:7 papers counted.',
      'rule',
      'title:Compared with November',
      'note:No counted papers in November.',
      'rule',
      'title:By shop',
    ]);
    expect(long.filter((r) => r.kind === 'group')).toHaveLength(7);
    expect(shape(long).filter((s) => s === 'title:Compared with November')).toHaveLength(1);
    expect(shape(long).filter((s) => s === 'total:TOTAL PHP=₱70.00')).toHaveLength(2);
    const longLastGroup = long.map((r) => r.kind).lastIndexOf('group');
    expect(shape(long).slice(longLastGroup + 1, longLastGroup + 6)).toEqual([
      'rule',
      'total:TOTAL PHP=₱70.00',
      'rule',
      'head:Made from 7 papers in your folder.',
      'total:Ligpit=0.00',
    ]);
    expect(long.find((r) => r.kind === 'title' && r.left === 'By shop')).toMatchObject({ right: 'Philippine Peso' });

    const drawers: Array<BookPaper['drawer']> = ['Receipts', 'Warranties', 'Bills', 'IDs', 'Medical', 'Important', null];
    const drawerBook = book(drawers.map((drawer, i) => paper({
      id: 100 + i, date: `2026-12-${String(i + 1).padStart(2, '0')}`, store: `Shop ${i + 1}`, totalMinor: '1000', drawer,
    })));
    const drawerRows = monthSheet(drawerBook, '2026-12', 'out', 'drawer', false);
    expect(shape(drawerRows).slice(3, 6)).toEqual(['total:TOTAL PHP=₱70.00', 'note:7 papers counted.', 'rule']);
    expect(shape(drawerRows).filter((s) => s === 'title:By drawer')).toHaveLength(1);
  });
});
