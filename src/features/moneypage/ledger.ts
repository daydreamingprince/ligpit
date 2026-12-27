// What the filed papers add up to. Whole smallest units in BigInt only, and each currency on its own.
import type { PossibleDouble } from '../../lib/ipc';
import { toDecimal, placesOf } from '../money/money';
import type { Book, BookPaper, BookProblem } from './core';

export type Way = 'out' | 'in';
/** Why a paper is in no total. */
export type Why = 'noDirection' | 'noAmount' | 'noCurrency' | 'unsure' | 'noDate';

export function why(p: BookPaper): Why | null {
  if (!p.moneyDirection) return 'noDirection';
  if (p.totalMinor === null) return 'noAmount';
  if (!p.currency) return 'noCurrency';
  if (p.amountNeedsCheck) return 'unsure';
  if (!p.date) return 'noDate';
  return null;
}

/** Papers missing from every total because their record could not be used. They have no date, so any month may miss them. */
export const unreadPapers = (book: Book) => book.problems.filter((p) => p.id !== null);

export const placesIn = (p: BookPaper) => p.places ?? placesOf(p.currency);
/** Saved with other places than the currency has, such as 12.50 in yen. */
export const oddPlaces = (p: BookPaper) => placesIn(p) !== placesOf(p.currency);

export const shopOf = (p: BookPaper) => p.store?.trim() || p.item?.trim() || 'No shop name';

export interface Total {
  currency: string;
  minor: bigint;
  count: number;
  /** Includes papers that may be the same payment, not yet answered. */
  doubtful: boolean;
}

export interface MonthBook {
  /** Counted papers, oldest first. */
  lines: BookPaper[];
  totals: Total[];
  /** Papers of this month, or of no month, that are in no total. */
  waiting: BookPaper[];
  /** Papers folded into another because the person said they are one payment. */
  folded: Map<number, BookPaper[]>;
  doubles: PossibleDouble[];
}

/** Which papers stand for another once a group is one payment. A paper that can count stands for it. */
function merged(book: Book) {
  const byId = new Map(book.papers.map((p) => [p.id, p]));
  const into = new Map<number, number>();
  for (const d of book.doubles) {
    if (d.decision !== 'same') continue;
    const group = d.ids.map((id) => byId.get(id)).filter((p): p is BookPaper => !!p);
    const chosen = group.find((p) => p.id === d.countId && !why(p)) ?? group.find((p) => !why(p));
    if (!chosen) continue;
    for (const p of group) if (p !== chosen) into.set(p.id, chosen.id);
  }
  return into;
}

/** A paper with no direction shows on both sides, waiting, so it cannot go missing. */
export const onSide = (p: BookPaper, way: Way) => p.moneyDirection === way || !p.moneyDirection;

/** Papers with no date, with duplicates folded into one payment counted under their group's paper. */
export const undatedPapers = (book: Book, way: Way) => {
  const into = merged(book);
  return book.papers.filter((p) => !p.date && onSide(p, way) && !into.has(p.id));
};

const byDate = (a: BookPaper, b: BookPaper) => (a.date ?? '').localeCompare(b.date ?? '') || a.id - b.id;

export function totalsOf(lines: BookPaper[], doubtful: ReadonlySet<number> = new Set()): Total[] {
  const out = new Map<string, Total>();
  for (const p of lines) {
    const currency = p.currency!;
    const total = out.get(currency) ?? { currency, minor: 0n, count: 0, doubtful: false };
    total.minor += BigInt(p.totalMinor!);
    total.count += 1;
    total.doubtful ||= doubtful.has(p.id);
    out.set(currency, total);
  }
  // The currency on the most papers prints first.
  return [...out.values()].sort((a, b) => b.count - a.count || a.currency.localeCompare(b.currency));
}

export const openDoubtful = (book: Book) => new Set(book.doubles.filter((d) => !d.decision).flatMap((d) => d.ids));

export function monthBook(book: Book, month: string, way: Way): MonthBook {
  const into = merged(book);
  const mine = book.papers.filter((p) => onSide(p, way) && (!p.date || p.date.startsWith(month)));
  const here = mine.filter((p) => !into.has(p.id)).sort(byDate);
  const lines = here.filter((p) => !why(p));
  const folded = new Map<number, BookPaper[]>();
  for (const p of book.papers) {
    const to = into.get(p.id);
    if (to !== undefined) folded.set(to, [...(folded.get(to) ?? []), p]);
  }
  const ids = new Set(mine.filter((p) => p.date).map((p) => p.id));
  return {
    lines,
    totals: totalsOf(lines, openDoubtful(book)),
    waiting: here.filter((p) => why(p)),
    folded,
    doubles: book.doubles.filter((d) => !d.decision && d.ids.some((id) => ids.has(id))),
  };
}

export type By = 'drawer' | 'shop';

export interface Group {
  label: string;
  minor: bigint;
  papers: BookPaper[];
}

/** Each currency's papers by drawer or by shop, largest first. */
export function groups(lines: BookPaper[], by: By): { currency: string; groups: Group[] }[] {
  return totalsOf(lines).map(({ currency }) => {
    const out = new Map<string, Group>();
    for (const p of lines) {
      if (p.currency !== currency) continue;
      const label = by === 'shop' ? shopOf(p) : (p.drawer ?? 'No drawer');
      const group = out.get(label) ?? { label, minor: 0n, papers: [] };
      group.minor += BigInt(p.totalMinor!);
      group.papers.push(p);
      out.set(label, group);
    }
    return { currency, groups: [...out.values()].sort((a, b) => (a.minor === b.minor ? a.label.localeCompare(b.label) : a.minor > b.minor ? -1 : 1)) };
  });
}

export const addMonths = (month: string, by: number) => {
  const [year, m] = month.split('-').map(Number);
  const at = year! * 12 + m! - 1 + by;
  return `${Math.floor(at / 12)}-${String((at % 12) + 1).padStart(2, '0')}`;
};

export const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
export const monthWord = (month: string) => MONTHS[Number(month.slice(5, 7)) - 1]!;
export const monthName = (month: string) => `${monthWord(month)} ${month.slice(0, 4)}`;

export interface Change {
  currency: string;
  now: bigint | null;
  before: bigint | null;
}

export function compare(book: Book, month: string, way: Way): { changes: Change[]; waitingBefore: number } {
  const now = monthBook(book, month, way).totals;
  const last = monthBook(book, addMonths(month, -1), way);
  const codes = [...new Set([...now, ...last.totals].map((t) => t.currency))];
  return {
    changes: codes.map((currency) => ({
      currency,
      now: now.find((t) => t.currency === currency)?.minor ?? null,
      before: last.totals.find((t) => t.currency === currency)?.minor ?? null,
    })),
    waitingBefore: last.waiting.filter((p) => p.date).length,
  };
}

/** The months with a paper in this direction, oldest first. */
export const monthsUsed = (book: Book, way: Way) =>
  [...new Set(book.papers.flatMap((p) => (onSide(p, way) && p.date ? [p.date.slice(0, 7)] : [])))].sort();

const REASONS: Record<Why, string> = { noDirection: 'money out or in not known', noAmount: 'no amount', noCurrency: 'no currency', unsure: 'amount not checked', noDate: 'no date' };

/** Every paper behind the receipt, the uncounted ones too. The core writes the file and stops names running as formulas. */
export function csvRows(of: MonthBook, unread: BookProblem[] = []): string[][] {
  const rows = [['Date', 'Shop', 'What', 'Drawer', 'Amount', 'Currency', 'Counted', 'Why not']];
  const add = (p: BookPaper, counted: boolean, reason: string) => {
    const amount = p.totalMinor === null ? '' : toDecimal(BigInt(p.totalMinor), placesIn(p));
    rows.push([p.date ?? '', shopOf(p), p.item ?? '', p.drawer ?? '', amount, p.currency ?? '', counted ? 'yes' : 'no', reason]);
  };
  const twice = new Set(of.doubles.flatMap((d) => d.ids));
  for (const p of of.lines) {
    add(p, true, twice.has(p.id) ? 'may be the same payment as another line' : '');
    for (const same of of.folded.get(p.id) ?? []) add(same, false, 'same payment as the line above');
  }
  for (const p of of.waiting) add(p, false, REASONS[why(p)!]);
  for (const p of unread) rows.push(['', '', p.name, '', '', '', 'no', 'couldn’t be read']);
  return rows;
}
