// The receipt as rows of words. The screen draws these, and the core draws the same ones into a PDF,
// so what is saved is what was read.
import { currencyName, formatMoney, formatNumber, toDecimal } from '../money/money';
import type { Book, BookPaper } from './core';
import { addMonths, compare, groups, monthBook, monthName, monthWord, MONTHS, monthsUsed, oddPlaces, placesIn, openDoubtful, shopOf, totalsOf, unreadPapers, undatedPapers, why, type By, type Total, type Why, type Way } from './ledger';

export const COVERED = '•••';

export type SheetRow =
  | { kind: 'head'; text: string; dim?: boolean }
  | { kind: 'rule' }
  | { kind: 'title'; left: string; right: string }
  | { kind: 'paper'; paper: number; day: string; shop: string; under: string; amount: string; doubtful?: boolean; spoken: string }
  | { kind: 'group'; key: string; papers: number[]; label: string; under: string; amount: string; spoken: string }
  | { kind: 'month'; month: string; label: string; under: string; amounts: string[]; spoken: string }
  | { kind: 'total'; label: string; amount: string }
  | { kind: 'note'; text: string };

const HEADLINE = 6;

export const WHY: Record<Why, string> = {
  noDirection: 'Out or in not known',
  noAmount: 'No amount',
  noCurrency: 'No currency',
  unsure: 'Amount hard to read',
  noDate: 'No date',
};

export type Layout = 'list' | By;

export const UNREAD = {
  damaged: 'its saved amount is damaged.',
  newer: 'saved by a newer Ligpit. Update Ligpit to count it.',
  unread: 'it couldn’t be opened.',
};

export const plural = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString('en-US')} ${n === 1 ? one : many}`;

/** A paper's own amount. With odd places it is written as saved, so it is never scaled by a guess. */
export const written = (p: BookPaper) => {
  const minor = BigInt(p.totalMinor!);
  if (oddPlaces(p)) return `${p.currency ?? ''} ${toDecimal(minor, placesIn(p))}`.trim();
  return p.currency ? formatMoney(minor, p.currency) : formatNumber(minor, null);
};

const amounts = (covered: boolean) => ({
  money: (minor: bigint, currency: string) => (covered ? COVERED : formatMoney(minor, currency)),
});

export const notCounted = (n: number) => `${plural(n, 'paper is', 'papers are')} not counted`;

export const unreadTitle = (n: number) => `${plural(n, 'paper')} couldn’t be read`;

/** Said above and below the totals, so they are never taken for all of it. */
const incomplete = (book: Book): SheetRow[] => {
  const n = unreadPapers(book).length;
  return n ? [{ kind: 'note', text: `Not complete: ${unreadTitle(n)}.` }] : [];
};

const unreadRows = (book: Book): SheetRow[] => {
  const unread = unreadPapers(book);
  if (!unread.length) return [];
  return [
    { kind: 'rule' },
    { kind: 'title', left: unreadTitle(unread.length), right: '' },
    ...unread.map((p): SheetRow => ({ kind: 'note', text: `${p.name}: ${UNREAD[p.reason]}` })),
  ];
};

const spokenAmount = (covered: boolean, amount: string) => (covered ? 'amount covered' : amount);

const dayMonth = (date: string | null) => (date ? `${Number(date.slice(8))} ${monthWord(date).slice(0, 3)}` : '—');

type Amount = (minor: bigint, currency: string) => string;

const totalRows = (totals: Total[], money: Amount): SheetRow[] => {
  const out: SheetRow[] = totals.map((t) => ({
    kind: 'total', label: `TOTAL ${t.currency}${t.doubtful ? ' *' : ''}`, amount: money(t.minor, t.currency),
  }));
  if (totals.some((t) => t.doubtful)) out.push({ kind: 'note', text: '* A payment may be in this twice. It is counted each time until you answer.' });
  if (totals.length > 1) out.push({ kind: 'note', text: 'Currencies are never added together.' });
  return out;
};

const countedLine = (counted: number, waiting: number) =>
  `${plural(counted, 'paper counted', 'papers counted')}${waiting ? `, ${waiting.toLocaleString('en-US')} not counted` : ''}.`;

const comparisonRows = (book: Book, month: string, way: Way, covered: boolean, money: Amount): SheetRow[] => {
  const before = monthWord(addMonths(month, -1));
  const { changes, waitingBefore } = compare(book, month, way);
  const out: SheetRow[] = [{ kind: 'title', left: `Compared with ${before}`, right: '' }];
  if (changes.every((c) => c.before === null)) {
    out.push({ kind: 'note', text: `No counted papers in ${before}.` });
    return out;
  }
  for (const c of changes) {
    if (c.before === null) out.push({ kind: 'note', text: `${c.currency}: ${money(c.now!, c.currency)}. Nothing in ${before}.` });
    else if (c.now === null) out.push({ kind: 'note', text: `${c.currency}: nothing now. ${before} had ${money(c.before, c.currency)}.` });
    else if (c.now === c.before) out.push({ kind: 'note', text: `${c.currency}: the same, ${money(c.now, c.currency)}.` });
    else {
      const more = c.now > c.before;
      const by = more ? c.now - c.before : c.before - c.now;
      // Covered, even "more" or "less" would tell something.
      out.push({ kind: 'note', text: covered ? `${c.currency}: ${COVERED}` : `${c.currency}: ${money(by, c.currency)} ${more ? 'more' : 'less'} than ${before}’s ${money(c.before, c.currency)}.` });
    }
  }
  if (waitingBefore) out.push({ kind: 'note', text: `${before} has ${plural(waitingBefore, 'paper')} not counted.` });
  return out;
};

export function monthSheet(book: Book, month: string, way: Way, layout: Layout, covered: boolean): SheetRow[] {
  const of = monthBook(book, month, way);
  const { money } = amounts(covered);
  const rows: SheetRow[] = [
    { kind: 'head', text: `${way === 'in' ? 'Money in' : 'Spending'} · ${monthName(month)}` },
    { kind: 'head', text: 'From papers you filed. Nothing else.', dim: true },
    { kind: 'rule' },
    ...incomplete(book),
  ];
  const doubtful = openDoubtful(book);
  const paperRow = (p: BookPaper, extra = ''): SheetRow => {
    const amount = p.totalMinor === null ? '?' : covered ? COVERED : written(p);
    const refund = p.totalMinor?.startsWith('-') ? 'Refund' : '';
    const under = [extra, refund, p.drawer ?? 'No drawer', p.type && p.type !== p.drawer ? p.type : ''].filter(Boolean).join(' · ');
    return {
      kind: 'paper', paper: p.id, day: dayMonth(p.date), shop: shopOf(p), under, amount, doubtful: doubtful.has(p.id) && !why(p),
      spoken: `${shopOf(p)}, ${p.date ? `${Number(p.date.slice(8))} ${monthWord(p.date)}` : 'no date'}, ${spokenAmount(covered, amount === '?' ? 'no amount' : amount)}, ${under}`,
    };
  };

  // A long month, or a long list of drawer or shop groups, says what matters first.
  const blocks = layout === 'list' ? [] : groups(of.lines, layout);
  const groupCount = blocks.reduce((n, block) => n + block.groups.length, 0);
  const long = layout === 'list' ? of.lines.length > HEADLINE : groupCount > HEADLINE;
  // The papers behind the totals: counted lines and the copies folded into them, never the waiting ones.
  const foldedCopies = of.lines.reduce((n, p) => n + (of.folded.get(p.id)?.length ?? 0), 0);
  const counted = of.lines.length + foldedCopies;
  const madeFrom = counted + of.waiting.filter((p) => p.date).length;
  const totals = totalRows(of.totals, money);
  const compared = of.lines.length || of.totals.length ? comparisonRows(book, month, way, covered, money) : [];

  if (!of.lines.length && !of.waiting.length) {
    const used = monthsUsed(book, way);
    if (!book.papers.length && !unreadPapers(book).length) {
      rows.push({ kind: 'note', text: 'Nothing to print yet.' }, { kind: 'note', text: 'Drop a receipt or bill in this window. It prints here once it’s filed.' });
    } else {
      rows.push({ kind: 'note', text: `${way === 'in' ? 'No money-in papers' : 'No papers'} dated ${monthName(month)}.` });
      if (used.length && month < used[0]!) rows.push({ kind: 'note', text: `The first is from ${monthName(used[0]!)}.` });
    }
  } else {
    if (long) {
      rows.push(...totals, { kind: 'note', text: countedLine(counted, of.waiting.length) }, { kind: 'rule' }, ...compared, { kind: 'rule' });
    }
    if (layout === 'list') {
      for (const p of of.lines) {
        const same = of.folded.get(p.id)?.length ?? 0;
        rows.push(paperRow(p, same ? `One payment, ${same + 1} papers` : ''));
      }
    } else {
      for (const block of blocks) {
        rows.push({ kind: 'title', left: `By ${layout}`, right: currencyName(block.currency) });
        for (const g of block.groups) {
          const amount = money(g.minor, block.currency);
          rows.push({
            kind: 'group', key: `${block.currency}/${g.label}`, papers: g.papers.map((p) => p.id), label: g.label,
            under: plural(g.papers.length, 'paper'), amount, spoken: `${g.label}, ${spokenAmount(covered, amount)}, ${plural(g.papers.length, 'paper')}`,
          });
        }
      }
    }
  }

  if (of.totals.length) {
    rows.push({ kind: 'rule' }, ...totals, ...incomplete(book));
  }

  if (of.waiting.length) {
    rows.push({ kind: 'rule' }, { kind: 'title', left: notCounted(of.waiting.length), right: '' });
    for (const p of of.waiting) rows.push(paperRow(p, WHY[why(p)!]));
  }

  if (compared.length && !long) rows.push({ kind: 'rule' }, ...compared);

  rows.push(...unreadRows(book), { kind: 'rule' });
  if (madeFrom) rows.push({ kind: 'head', text: `Made from ${plural(madeFrom, 'paper')} in your folder.`, dim: true });
  rows.push({ kind: 'total', label: 'Ligpit', amount: '0.00' });
  return rows;
}

export function yearSheet(book: Book, year: string, way: Way, covered: boolean): SheetRow[] {
  const { money } = amounts(covered);
  const rows: SheetRow[] = [
    { kind: 'head', text: `${way === 'in' ? 'Money in' : 'Spending'} · ${year}` },
    { kind: 'head', text: 'From papers you filed. Nothing else.', dim: true },
    { kind: 'rule' },
    ...incomplete(book),
  ];
  const sums = new Map<string, { minor: bigint; count: number; doubtful: boolean }>();
  let waiting = 0;
  const books = MONTHS.map((_, i) => monthBook(book, `${year}-${String(i + 1).padStart(2, '0')}`, way));
  // Every month lists its currencies in the order the year's totals do.
  const order = totalsOf(books.flatMap((b) => b.lines)).map((t) => t.currency);
  MONTHS.forEach((label, i) => {
    const month = `${year}-${String(i + 1).padStart(2, '0')}`;
    const of = books[i]!;
    // Undated papers are in no month, so they are counted once, below.
    const unsettled = of.waiting.filter((p) => p.date).length;
    waiting += unsettled;
    const said = [...of.totals].sort((a, b) => order.indexOf(a.currency) - order.indexOf(b.currency)).map((t) => `${money(t.minor, t.currency)}${t.doubtful ? ' *' : ''}`);
    for (const t of of.totals) {
      const sum = sums.get(t.currency) ?? { minor: 0n, count: 0, doubtful: false };
      sum.minor += t.minor;
      sum.count += t.count;
      sum.doubtful ||= t.doubtful;
      sums.set(t.currency, sum);
    }
    const under = [of.lines.length ? plural(of.lines.length, 'paper') : '', unsettled ? `${unsettled} not counted` : ''].filter(Boolean).join(' · ');
    rows.push({
      kind: 'month', month, label, under, amounts: said.length ? said : ['—'],
      spoken: `${label}, ${said.length ? spokenAmount(covered, said.join(', ')) : 'nothing counted'}${under ? `, ${under}` : ''}`,
    });
  });
  if (sums.size) {
    rows.push({ kind: 'rule' });
    for (const [currency, sum] of [...sums].sort((a, b) => b[1].count - a[1].count || a[0].localeCompare(b[0]))) {
      rows.push({ kind: 'total', label: `${year} ${currency}${sum.doubtful ? ' *' : ''}`, amount: money(sum.minor, currency) });
    }
    if ([...sums.values()].some((s) => s.doubtful)) rows.push({ kind: 'note', text: '* A payment may be in this twice.' });
    if (sums.size > 1) rows.push({ kind: 'note', text: 'Currencies are never added together.' });
    rows.push(...incomplete(book));
  }
  const undated = undatedPapers(book, way).length;
  if (waiting) rows.push({ kind: 'note', text: `${notCounted(waiting)}. Open a month to settle them.` });
  if (undated) rows.push({ kind: 'note', text: `${plural(undated, 'paper has', 'papers have')} no date, so no month.` });
  rows.push(...unreadRows(book), { kind: 'rule' }, { kind: 'total', label: 'Ligpit', amount: '0.00' });
  return rows;
}
