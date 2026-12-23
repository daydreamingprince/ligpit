// Made-up filed papers with amounts, for the development page and tests. Every name is invented.
import type { DocKind, MoneyData, MoneyDirection, MoneyPaper, PossibleDouble } from '../lib/ipc';
import { formatMoney, formatNumber } from '../features/money/money';
import { fake, type FakePaper } from './papers';

export interface MoneyDemo {
  data: MoneyData;
  /** A picture for each, so a line can bring its paper out. */
  papers: FakePaper[];
}

interface Extra {
  currency?: string | null;
  kind?: DocKind;
  way?: MoneyDirection;
  check?: boolean;
}

type Row = [date: string | null, store: string, type: string, minor: string, extra?: Extra];

const ROWS: Row[] = [
  ['2026-08-19', 'Sari Mart Luntian', 'Groceries', '64250'],
  ['2026-08-27', 'Northgate Water', 'Utilities', '41200', { kind: 'bill' }],
  ['2026-09-06', 'Fibra Loma', 'Internet', '169900', { kind: 'bill' }],
  ['2026-09-11', 'Sari Mart Luntian', 'Groceries', '98400'],
  ['2026-10-03', 'Reelbox', 'Subscriptions', '900', { currency: 'USD' }],
  ['2026-10-06', 'Fibra Loma', 'Internet', '169900', { kind: 'bill' }],
  ['2026-10-11', 'Sari Mart Luntian', 'Groceries', '218475'],
  ['2026-10-16', 'Botica Dalisay', 'Medicine', '86500'],
  ['2026-10-24', 'Maison Verlet', 'Eating out', '4250', { currency: 'EUR' }],
  ['2026-11-04', 'Sari Mart Luntian', 'Groceries', '305120'],
  ['2026-11-06', 'Fibra Loma', 'Internet', '169900', { kind: 'bill' }],
  ['2026-11-09', 'Hilltop Power', 'Utilities', '211300', { kind: 'bill' }],
  ['2026-11-14', 'Pineridge Outfitters', 'Home', '5899', { currency: 'USD' }],
  ['2026-11-28', 'Botica Dalisay', 'Medicine', '47250'],
  ['2026-12-02', 'Sari Mart Luntian', 'Groceries', '247350'],
  ['2026-12-03', 'Reelbox', 'Subscriptions', '1100', { currency: 'USD' }],
  ['2026-12-06', 'Fibra Loma', 'Internet', '169900', { kind: 'bill' }],
  ['2026-12-08', 'Atelier Cloud', 'Subscriptions', '499', { currency: 'EUR' }],
  ['2026-12-10', 'Hilltop Power', 'Utilities', '184000', { kind: 'bill' }],
  ['2026-12-12', 'Hilltop Power', 'Utilities', '184000', { kind: 'unknown' }],
  ['2026-12-12', 'Hilltop Power', 'Utilities', '184000'],
  ['2026-12-13', 'Sari Mart Luntian', 'Groceries', '132890'],
  ['2026-12-15', 'Botica Dalisay', 'Medicine', '59875'],
  ['2026-12-17', 'Pineridge Outfitters', 'Home', '3450', { currency: 'USD' }],
  ['2026-12-18', 'Corner Hardware Uno', 'Home', '125000', { currency: null }],
  ['2026-12-19', 'Maison Verlet', 'Eating out', '6840', { currency: 'EUR' }],
  ['2026-12-20', 'Sari Mart Luntian', 'Groceries', '-12500'],
  ['2026-12-21', 'Kopi Alon', 'Eating out', '28500'],
  ['2026-12-14', 'Barrio Studio', 'Payslip', '1850000', { way: 'in', kind: 'unknown' }],
  ['2026-12-21', 'Tala Freelance Co.', 'Payment received', '45000', { currency: 'USD', way: 'in', kind: 'unknown' }],
  [null, 'Kiosk 14', 'Eating out', '9500'],
];

export function moneyDemo(rows: Row[] = ROWS, today = '2026-12-23'): MoneyDemo {
  const papers: FakePaper[] = [];
  const out: MoneyPaper[] = rows.map(([date, store, type, minor, extra = {}], i) => {
    const id = 7000 + i;
    const kind = extra.kind ?? 'receipt';
    const item = type.toLowerCase();
    const paper = fake(id, kind === 'bill' ? 'bill' : 'receipt', { store, item, date: date ?? '2026-12-01' });
    paper.view = { ...paper.view, shelf: kind === 'bill' ? 'Bills' : 'Receipts', date, store, item, state: 'filed', path: `filed/${id}.${paper.view.ext}` };
    const currency = extra.currency === undefined ? 'PHP' : extra.currency;
    paper.total = currency ? formatMoney(BigInt(minor), currency) : formatNumber(BigInt(minor), null);
    papers.push(paper);
    return {
      id, date, store, item, type, docKind: kind, totalMinor: minor,
      currency,
      moneyDirection: extra.way ?? 'out', amountNeedsCheck: !!extra.check,
    };
  });
  // The card says shop and amount are the same, so only papers for which that is true are in it.
  const hilltop = out.filter((p) => p.store === 'Hilltop Power' && p.date?.startsWith('2026-12'));
  const alike = (a: MoneyPaper, b: MoneyPaper) => a.totalMinor === b.totalMinor && a.currency === b.currency;
  const same = hilltop.map((first) => hilltop.filter((p) => alike(first, p))).find((group) => group.length > 1) ?? [];
  const kinds = same.map((p) => `a ${p.docKind === 'unknown' ? 'payment' : p.docKind}`);
  const doubles: PossibleDouble[] = same.length
    ? [{ ids: same.map((p) => p.id), countId: same.at(-1)!.id, reason: `Same shop, amount and reference HP-4471: ${kinds.slice(0, -1).join(', ')} and ${kinds.at(-1)}.`, decision: null }]
    : [];
  return { data: { today, papers: out, doubles }, papers };
}
