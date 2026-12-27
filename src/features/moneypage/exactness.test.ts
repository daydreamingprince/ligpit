// A separate, plain adder over 2,100 deterministic random invented books. It shares no
// adding, sorting, folding or formatting code with the Money page.
import { describe, expect, it } from 'vitest';
import type { Book, BookPaper } from './core';
import { compare, monthBook, type Total } from './ledger';
import { monthSheet, yearSheet, type SheetRow } from './sheet';

const ZERO = ['JPY', 'KRW', 'VND'] as const;
const TWO = ['PHP', 'USD', 'EUR', 'SGD', 'GBP'] as const;
const THREE = ['KWD', 'BHD', 'JOD', 'OMR'] as const;
const ALL_CURRENCIES = [...ZERO, ...TWO, ...THREE];
const PLACES: Record<string, number> = {
  JPY: 0, KRW: 0, VND: 0,
  PHP: 2, USD: 2, EUR: 2, SGD: 2, GBP: 2,
  KWD: 3, BHD: 3, JOD: 3, OMR: 3,
};
const MONTHS = ['01', '02', '03', '04', '05', '06', '07', '08', '09', '10', '11', '12'] as const;
const YEARS = ['2023', '2024', '2025'] as const;
const WAYS = ['out', 'in'] as const;
const SHOPS = [
  'Fennel & Rye', 'Hilltop Hardware', 'Moss & Moon Bakery', 'Cinder Stationery', 'Copper Kettle Tea',
  'Willow Bindery', 'Juniper Post', 'Pebble Market', 'Brass Anchor Repairs', 'Larkspur Print',
  'Maple Lane Laundry', 'Orchard Row Books', 'Saffron Tile Shop', 'Tallow & Twine', 'Vesper Bike Works',
] as const;
const ITEMS = ['groceries', 'tea', 'paper', 'thread', 'lamps', 'paint', 'tiles', 'repairs', 'books', 'laundry'] as const;
const TYPES = ['Groceries', 'Household', 'Repairs', 'Hobby', 'Transport', 'Stationery'] as const;
const DRAWERS: Array<BookPaper['drawer']> = [null, 'Receipts', 'Warranties', 'Bills', 'IDs', 'Medical', 'Important'];
const I64_MAX = 9223372036854775807n;

type Way = 'out' | 'in';
interface ExpectedTotal {
  minor: bigint;
  count: number;
  doubtful: boolean;
}
type ExpectedTotals = Map<string, ExpectedTotal>;

function makeRandom(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const random = makeRandom(0x5eedc0de);
const pick = <T,>(items: readonly T[]): T => items[Math.floor(random() * items.length)]!;
const int = (low: number, high: number) => low + Math.floor(random() * (high - low + 1));
const chance = (p: number) => random() < p;

/** Small to i64-max amounts, with nonzero low digits so any rounding shows. */
function magnitude() {
  const roll = random();
  if (roll < 0.27) return BigInt(int(1, 99_999));
  if (roll < 0.52) return BigInt(int(100_000, 9_999_999)) * 1000n + BigInt(int(1, 999));
  if (roll < 0.74) return (1n << 53n) + BigInt(int(1, 9_999_999));
  if (roll < 0.9) return 9_000_000_000_000_000_000n + BigInt(int(1, 9_999_999));
  return I64_MAX - BigInt(int(0, 999_999));
}

/** Below 10^12, so a book's refund currency stays far inside i64 when refunds exceed purchases. */
function moderate() {
  const roll = random();
  if (roll < 0.5) return BigInt(int(1, 99_999));
  if (roll < 0.9) return BigInt(int(100_000, 999_999_999)) + BigInt(int(1, 999));
  return BigInt(int(1_000_000_000, 9_999_999_999)) * 100n + BigInt(int(1, 99));
}

function sortedIds(ids: number[]) {
  return [...ids].sort((a, b) => a - b).join(',');
}

function totalKeys(totals: ExpectedTotals | Total[]) {
  const rows = Array.isArray(totals)
    ? totals.map((t) => [t.currency, t.minor, t.count, t.doubtful] as const)
    : [...totals.entries()].map(([currency, t]) => [currency, t.minor, t.count, t.doubtful] as const);
  return rows
    .map(([currency, minor, count, doubtful]) => `${currency}:${minor}/${count}/${doubtful ? 'open' : 'settled'}`)
    .sort()
    .join(' | ');
}

function assertTotals(actual: Total[], expected: ExpectedTotals, where: string) {
  const got = totalKeys(actual);
  const want = totalKeys(expected);
  if (got !== want) throw new Error(`${where}\n  expected ${want || '(none)'}\n  got      ${got || '(none)'}`);
}

function parseDisplayed(text: string, places: number, where: string): bigint {
  let body = text.trim();
  if (body.endsWith(' *')) body = body.slice(0, -2);
  const negative = body.includes('−') || body.startsWith('-');
  body = body.replace(/[−-]/g, '').trim();
  const found = /^[^\d]*(\d[\d,]*(?:\.\d+)?)$/.exec(body);
  if (!found) throw new Error(`${where}: couldn't read the amount ${JSON.stringify(text)}`);
  const raw = found[1]!;
  const [whole, fraction = ''] = raw.split('.');
  if (fraction.length !== places) throw new Error(`${where}: ${JSON.stringify(text)} has ${fraction.length} decimal places, expected ${places}`);
  if (whole!.includes(',') && !/^\d{1,3}(,\d{3})+$/.test(whole!)) throw new Error(`${where}: bad thousands in ${JSON.stringify(text)}`);
  const value = BigInt(whole!.replaceAll(',', '') + fraction);
  return negative ? -value : value;
}

function assertSheetTotals(
  rows: SheetRow[],
  expected: ExpectedTotals,
  when: { kind: 'month' } | { kind: 'year'; year: string },
  where: string,
) {
  const seen = new Map<string, { minor: bigint; doubtful: boolean }>();
  for (const row of rows) {
    if (row.kind !== 'total' || row.label === 'Ligpit') continue;
    let currency: string;
    let doubtful: boolean;
    if (when.kind === 'month') {
      const found = /^TOTAL ([A-Z]{3})( \*)?$/.exec(row.label);
      if (!found) throw new Error(`${where}: unexpected total label ${JSON.stringify(row.label)}`);
      currency = found[1]!;
      doubtful = !!found[2];
    } else {
      const prefix = `${when.year} `;
      const found = /^([A-Z]{3})( \*)?$/.exec(row.label.slice(prefix.length));
      if (!row.label.startsWith(prefix) || !found) throw new Error(`${where}: unexpected year total label ${JSON.stringify(row.label)}`);
      currency = found[1]!;
      doubtful = !!found[2];
    }
    const places = PLACES[currency];
    const wanted = expected.get(currency);
    if (places === undefined || !wanted) throw new Error(`${where}: unexpected total for ${currency}`);
    const minor = parseDisplayed(row.amount, places, `${where} ${row.label}`);
    if (minor !== wanted.minor) throw new Error(`${where}: ${currency} shows ${row.amount} (${minor}) not ${wanted.minor}`);
    if (doubtful !== wanted.doubtful) throw new Error(`${where}: ${currency} star is ${doubtful}, expected ${wanted.doubtful}`);
    const already = seen.get(currency);
    if (already && (already.minor !== minor || already.doubtful !== doubtful)) throw new Error(`${where}: two different totals for ${currency}`);
    seen.set(currency, { minor, doubtful });
  }
  const got = [...seen.keys()].sort().join(',');
  const want = [...expected.keys()].sort().join(',');
  if (got !== want) throw new Error(`${where}: total rows for [${got}] not [${want}]`);
}

interface GroupExpected {
  currency: string;
  minor: bigint;
  ids: number[];
}

function expectedGroups(lines: BookPaper[], by: 'drawer' | 'shop') {
  const map = new Map<string, GroupExpected>();
  for (const p of lines) {
    const currency = p.currency!;
    const label = by === 'drawer' ? (p.drawer ?? 'No drawer') : (p.store?.trim() || p.item?.trim() || 'No shop name');
    const key = `${currency}/${label}`;
    const group = map.get(key) ?? { currency, minor: 0n, ids: [] };
    group.minor += BigInt(p.totalMinor!);
    group.ids.push(p.id);
    map.set(key, group);
  }
  return map;
}

function assertGroups(rows: SheetRow[], lines: BookPaper[], by: 'drawer' | 'shop', where: string) {
  const expected = expectedGroups(lines, by);
  const seen = new Set<string>();
  for (const row of rows) {
    if (row.kind !== 'group') continue;
    const wanted = expected.get(row.key);
    if (!wanted) throw new Error(`${where}: unexpected group ${row.key}`);
    const places = PLACES[wanted.currency]!;
    const minor = parseDisplayed(row.amount, places, `${where} ${row.key}`);
    if (minor !== wanted.minor) throw new Error(`${where}: group ${row.key} shows ${row.amount} (${minor}) not ${wanted.minor}`);
    if (sortedIds(row.papers) !== sortedIds(wanted.ids)) throw new Error(`${where}: group ${row.key} papers differ`);
    seen.add(row.key);
  }
  const got = [...seen].sort().join('|');
  const want = [...expected.keys()].sort().join('|');
  if (got !== want) throw new Error(`${where}: groups [${got}] not [${want}]`);
}

interface View {
  lines: BookPaper[];
  totals: ExpectedTotals;
  waiting: number[];
}

function rulesOf(book: Book) {
  const byId = new Map(book.papers.map((p) => [p.id, p]));
  const countable = (p: BookPaper) =>
    (p.moneyDirection === 'out' || p.moneyDirection === 'in')
    && p.totalMinor !== null && !!p.currency && !p.amountNeedsCheck && !!p.date;
  const folded = new Map<number, number>();
  for (const d of book.doubles) {
    if (d.decision !== 'same') continue;
    const members = d.ids.map((id) => byId.get(id)).filter((p): p is BookPaper => !!p);
    // The named paper stands once countable; otherwise the first countable copy does.
    const chosen = members.find((p) => p.id === d.countId && countable(p)) ?? members.find(countable);
    if (!chosen) continue;
    for (const p of members) if (p.id !== chosen.id) folded.set(p.id, chosen.id);
  }
  const foldedByChosen = new Map<number, number[]>();
  for (const p of book.papers) {
    const chosen = folded.get(p.id);
    if (chosen === undefined) continue;
    const copies = foldedByChosen.get(chosen) ?? [];
    copies.push(p.id);
    foldedByChosen.set(chosen, copies);
  }
  const open = new Set(book.doubles.filter((d) => !d.decision).flatMap((d) => d.ids));
  const add = (totals: ExpectedTotals, p: BookPaper) => {
    const currency = p.currency!;
    const total = totals.get(currency) ?? { minor: 0n, count: 0, doubtful: false };
    total.minor += BigInt(p.totalMinor!);
    total.count += 1;
    total.doubtful ||= open.has(p.id);
    totals.set(currency, total);
  };
  const view = (month: string, way: Way): View => {
    const lines: BookPaper[] = [];
    const waiting: number[] = [];
    for (const p of book.papers) {
      if (folded.has(p.id)) continue;
      if (p.moneyDirection !== way && p.moneyDirection !== null) continue;
      if (p.date && !p.date.startsWith(month)) continue;
      if (countable(p)) lines.push(p);
      else waiting.push(p.id);
    }
    const totals: ExpectedTotals = new Map();
    for (const p of lines) add(totals, p);
    return { lines, totals, waiting };
  };
  const year = (yy: string, way: Way): ExpectedTotals => {
    const totals: ExpectedTotals = new Map();
    for (const p of book.papers) {
      if (folded.has(p.id) || p.moneyDirection !== way || !countable(p)) continue;
      if (!p.date!.startsWith(`${yy}-`)) continue;
      add(totals, p);
    }
    return totals;
  };
  return { folded, foldedByChosen, view, year };
}

function assertFolded(of: ReturnType<typeof monthBook>, expected: Map<number, number[]>, where: string) {
  const format = (entries: Array<[number, number[]]>) => entries.map(([chosen, ids]) => `${chosen}:[${sortedIds(ids)}]`).sort().join(' | ');
  const got = format([...of.folded].map(([chosen, copies]) => [chosen, copies.map((p) => p.id)]));
  const want = format([...expected]);
  if (got !== want) throw new Error(`${where}: folded [${got}] not [${want}]`);
}

function checkYearSheet(
  book: Book,
  yy: string,
  way: Way,
  expectedYear: ExpectedTotals,
  expectedMonths: Map<string, ExpectedTotals>,
  where: string,
) {
  const rows = yearSheet(book, yy, way, false);
  assertSheetTotals(rows, expectedYear, { kind: 'year', year: yy }, `${where} year`);
  // The year lists currencies by how many papers they had, then by code.
  const order = [...expectedYear.entries()]
    .sort((a, b) => b[1].count - a[1].count || a[0].localeCompare(b[0]))
    .map(([currency]) => currency);
  const seen = new Set<string>();
  for (const row of rows) {
    if (row.kind !== 'month') continue;
    seen.add(row.month);
    const expectedMonth = expectedMonths.get(row.month);
    if (!expectedMonth) throw new Error(`${where}: unexpected month row ${row.month}`);
    const currencies = order.filter((currency) => expectedMonth.has(currency));
    if (!currencies.length) {
      if (row.amounts.length !== 1 || row.amounts[0] !== '—') throw new Error(`${where} ${row.month}: expected '—', got ${row.amounts.join(', ')}`);
      continue;
    }
    if (row.amounts.length !== currencies.length) throw new Error(`${where} ${row.month}: expected ${currencies.length} amounts, got ${row.amounts.length}`);
    currencies.forEach((currency, i) => {
      const raw = row.amounts[i]!;
      const doubtful = raw.endsWith(' *');
      const text = doubtful ? raw.slice(0, -2) : raw;
      const places = PLACES[currency]!;
      const minor = parseDisplayed(text, places, `${where} ${row.month} ${currency}`);
      const wanted = expectedMonth.get(currency)!;
      if (minor !== wanted.minor) throw new Error(`${where} ${row.month} ${currency}: shows ${text} (${minor}) not ${wanted.minor}`);
      if (doubtful !== wanted.doubtful) throw new Error(`${where} ${row.month} ${currency}: star is ${doubtful}, expected ${wanted.doubtful}`);
    });
  }
  const months = MONTHS.map((m) => `${yy}-${m}`);
  if (months.some((m) => !seen.has(m)) || seen.size !== 12) throw new Error(`${where}: month rows were ${[...seen].join(', ')}`);
}

function previousMonth(month: string) {
  const [yy, mm] = month.split('-').map(Number);
  const at = yy! * 12 + mm! - 2;
  return `${Math.floor(at / 12)}-${String((at % 12) + 1).padStart(2, '0')}`;
}

describe('exactness', () => {
  it('adds 2,100 random invented books exactly, each currency on its own and never rounded', () => {
    const BOOKS = 2_100;
    const stats = {
      negativeTotals: 0,
      doubtfulTotals: 0,
      multiCurrencyMonths: 0,
      sameGroups: 0,
      noCountableGroups: 0,
      fallbackGroups: 0,
      openGroups: 0,
      differentGroups: 0,
      unlinkedCopies: 0,
      noDates: 0,
      noDirections: 0,
      missingAmounts: 0,
      missingCurrencies: 0,
      amountsToCheck: 0,
      oddPlaces: 0,
      hugePositives: 0,
      hugeNegatives: 0,
      outOfYear: 0,
      foldedAcrossMonths: 0,
    };
    const usedCurrencies = new Set<string>();
    const currencyEntries: Record<string, number> = {};

    for (let index = 0; index < BOOKS; index += 1) {
      let nextId = 1;
      const year = pick(YEARS);
      const zero = pick(ZERO);
      const twoA = pick(TWO);
      const twoB = pick(TWO.filter((currency) => currency !== twoA));
      const three = pick(THREE);
      const selected = [zero, twoA, twoB, three];
      if (chance(0.35)) selected.push(pick(ALL_CURRENCIES.filter((currency) => !selected.includes(currency))));
      const refundCurrency = pick(selected);
      const otherCurrencies = selected.filter((currency) => currency !== refundCurrency);
      const hugeCurrency = pick(otherCurrencies);
      const refundMonth = pick(MONTHS);
      const refundWay = pick(WAYS);
      for (const currency of selected) usedCurrencies.add(currency);

      const makePaper = (over: Partial<BookPaper> = {}): BookPaper => {
        const currency = over.currency === undefined ? pick(selected) : over.currency;
        const places = over.places ?? (currency ? PLACES[currency]! : 2);
        const defaultTotal = currency === refundCurrency
          ? (chance(0.12) ? -moderate() : moderate()).toString()
          : (chance(0.16) ? -magnitude() : magnitude()).toString();
        const base: BookPaper = {
          id: nextId++,
          date: `${year}-${pick(MONTHS)}-${String(int(1, 28)).padStart(2, '0')}`,
          store: chance(0.06) ? null : pick(SHOPS),
          item: chance(0.08) ? null : pick(ITEMS),
          type: chance(0.25) ? null : pick(TYPES),
          docKind: pick(['receipt', 'bill', 'unknown'] as const),
          drawer: pick(DRAWERS),
          totalMinor: defaultTotal,
          currency,
          places,
          moneyDirection: pick(WAYS),
          amountNeedsCheck: false,
        };
        return { ...base, ...over };
      };
      const day = (month: string) => `${year}-${month}-${String(int(1, 28)).padStart(2, '0')}`;

      const papers: BookPaper[] = [];
      const doubles: Book['doubles'] = [];

      // Regular papers in every chosen currency, both directions, and with nonzero low digits.
      for (const currency of selected) {
        const months = currency === refundCurrency ? MONTHS.filter((m) => m !== refundMonth) : MONTHS;
        const count = int(2, 4);
        for (let n = 0; n < count; n += 1) {
          const way = n % 2 === 0 ? 'out' : 'in';
          const date = `${year}-${pick(months)}-${String(int(1, 28)).padStart(2, '0')}`;
          papers.push(makePaper({
            currency, moneyDirection: way, date,
            ...(n === 0 ? { totalMinor: String(int(101, 99_999)) } : {}),
          }));
        }
      }

      // Very large positive and sometimes negative amounts, past both 2^53 and i64 when summed.
      papers.push(makePaper({
        currency: hugeCurrency,
        totalMinor: (9_000_000_000_000_000_000n + BigInt(int(1, 9_999_999))).toString(),
        date: day(pick(MONTHS)), moneyDirection: pick(WAYS),
      }));
      stats.hugePositives += 1;
      if (index % 3 === 0) {
        const currency = pick(otherCurrencies);
        papers.push(makePaper({
          currency,
          totalMinor: (-(9_000_000_000_000_000_000n + BigInt(int(1, 9_999_999)))).toString(),
          date: day(pick(MONTHS)), moneyDirection: pick(WAYS),
        }));
        stats.hugeNegatives += 1;
      }

      // A refund larger than the month's purchases makes this currency's month total negative.
      const refundShop = pick(SHOPS);
      const refundDrawer = pick(DRAWERS);
      const purchase = BigInt(int(10_000, 9_999_999));
      const extra = BigInt(int(1, 99_999));
      papers.push(makePaper({
        currency: refundCurrency, date: day(refundMonth), moneyDirection: refundWay,
        totalMinor: purchase.toString(), store: refundShop, drawer: refundDrawer,
        docKind: 'receipt', amountNeedsCheck: false, places: PLACES[refundCurrency]!,
      }));
      papers.push(makePaper({
        currency: refundCurrency, date: day(refundMonth), moneyDirection: refundWay,
        totalMinor: (-(purchase + extra)).toString(), store: refundShop, drawer: refundDrawer,
        docKind: 'bill', amountNeedsCheck: false, places: PLACES[refundCurrency]!,
      }));

      // Papers with one missing or uncertain part: none may count in any total.
      const missingCurrency = pick(selected);
      papers.push(makePaper({
        currency: missingCurrency, date: day(pick(MONTHS)), moneyDirection: pick(WAYS), totalMinor: null,
      }));
      stats.missingAmounts += 1;
      papers.push(makePaper({
        currency: null, places: 2, totalMinor: magnitude().toString(), date: day(pick(MONTHS)), moneyDirection: pick(WAYS),
      }));
      stats.missingCurrencies += 1;
      const unsureCurrency = pick(selected);
      const odd = index % 7 === 0;
      papers.push(makePaper({
        currency: unsureCurrency, totalMinor: magnitude().toString(), date: day(pick(MONTHS)),
        moneyDirection: pick(WAYS), amountNeedsCheck: true,
        ...(odd ? { places: PLACES[unsureCurrency] === 0 ? 2 : PLACES[unsureCurrency] === 3 ? 2 : 3 } : {}),
      }));
      stats.amountsToCheck += 1;
      if (odd) stats.oddPlaces += 1;
      papers.push(makePaper({
        currency: pick(selected), date: null, moneyDirection: pick(WAYS),
        totalMinor: (chance(0.25) ? -magnitude() : magnitude()).toString(),
      }));
      stats.noDates += 1;
      papers.push(makePaper({
        currency: pick(selected), date: day(pick(MONTHS)), moneyDirection: null,
        totalMinor: magnitude().toString(),
      }));
      stats.noDirections += 1;

      const groupCurrencies = selected.filter((currency) => currency !== refundCurrency);
      const groupCurrency = pick(groupCurrencies);
      const groupWay = pick(WAYS);
      const groupShop = pick(SHOPS);

      if (index % 9 === 0) {
        // A one-payment group with no countable paper folds nothing and counts nothing.
        const amount = magnitude().toString();
        const month = pick(MONTHS);
        const noAmount = makePaper({ currency: groupCurrency, moneyDirection: groupWay, store: groupShop, date: day(month), totalMinor: null });
        const unsure = makePaper({ currency: groupCurrency, moneyDirection: groupWay, store: groupShop, date: day(month), totalMinor: amount, amountNeedsCheck: true });
        const noDate = makePaper({ currency: groupCurrency, moneyDirection: groupWay, store: groupShop, date: null, totalMinor: amount });
        papers.push(noAmount, unsure, noDate);
        const ids = [noAmount.id, unsure.id, noDate.id];
        doubles.push({ ids, countId: pick(ids), reason: 'You said these are one payment.', decision: 'same' });
        stats.sameGroups += 1;
        stats.noCountableGroups += 1;
      } else if (index % 5 === 0) {
        // The named paper cannot count, so another countable copy stands for the group.
        const amount = magnitude().toString();
        const month = pick(MONTHS);
        const invalidKind = index % 3;
        const invalid = makePaper({
          currency: groupCurrency, moneyDirection: groupWay, store: groupShop,
          date: invalidKind === 1 ? null : day(month),
          totalMinor: invalidKind === 0 ? null : amount,
          amountNeedsCheck: invalidKind === 2,
        });
        const valid1 = makePaper({ currency: groupCurrency, moneyDirection: groupWay, store: groupShop, date: day(pick(MONTHS)), totalMinor: amount });
        const valid2 = makePaper({ currency: groupCurrency, moneyDirection: groupWay, store: groupShop, date: day(pick(MONTHS)), totalMinor: amount });
        papers.push(invalid, valid1, valid2);
        const ids = index % 2 === 0 ? [invalid.id, valid1.id, valid2.id] : [valid1.id, invalid.id, valid2.id];
        doubles.push({ ids, countId: invalid.id, reason: 'You said these are one payment.', decision: 'same' });
        stats.sameGroups += 1;
        stats.fallbackGroups += 1;
        if (invalidKind === 1) stats.foldedAcrossMonths += 1;
      } else {
        // Copies of one payment, some dated in different months, all folded into one paper.
        const amount = magnitude().toString();
        const baseMonth = pick(MONTHS);
        const ids: number[] = [];
        const copies = int(2, 4);
        for (let n = 0; n < copies; n += 1) {
          const month = n === 0 ? baseMonth : index % 2 === 0 && n === 1 ? pick(MONTHS) : baseMonth;
          const copy = makePaper({ currency: groupCurrency, moneyDirection: groupWay, store: groupShop, date: day(month), totalMinor: amount });
          papers.push(copy);
          ids.push(copy.id);
          if (n === 1 && month !== baseMonth) stats.foldedAcrossMonths += 1;
        }
        doubles.push({ ids, countId: pick(ids), reason: 'Same shop and amount, dates close together.', decision: 'same' });
        stats.sameGroups += 1;
      }

      const addCopyGroup = (decision: null | 'different') => {
        const currency = pick(groupCurrencies);
        const way = pick(WAYS);
        const shop = pick(SHOPS);
        const amount = magnitude().toString();
        const baseMonth = pick(MONTHS);
        const ids: number[] = [];
        const copies = int(2, 3);
        for (let n = 0; n < copies; n += 1) {
          const month = n > 0 && chance(0.35) ? pick(MONTHS) : baseMonth;
          const copy = makePaper({
            currency, moneyDirection: way, store: shop, date: day(month), totalMinor: amount, docKind: n === 0 ? 'receipt' : 'bill',
          });
          papers.push(copy);
          ids.push(copy.id);
        }
        doubles.push({ ids, countId: ids[0]!, reason: 'Same shop and amount, dates close together.', decision });
        if (decision === null) stats.openGroups += 1;
        else stats.differentGroups += 1;
      };
      if (index % 4 !== 0) addCopyGroup(null);
      if (index % 3 === 0) addCopyGroup('different');

      // A copy that is not in any one-payment group counts separately.
      const original = papers.find((p) => p.currency !== refundCurrency
        && (p.moneyDirection === 'out' || p.moneyDirection === 'in')
        && p.totalMinor !== null && !!p.date && !p.amountNeedsCheck)!;
      papers.push(makePaper({
        currency: original.currency, moneyDirection: original.moneyDirection, date: original.date,
        store: original.store, item: original.item, type: original.type, docKind: original.docKind,
        drawer: original.drawer, totalMinor: original.totalMinor, amountNeedsCheck: false, places: original.places,
      }));
      stats.unlinkedCopies += 1;

      if (index % 4 === 0) {
        const currency = pick(groupCurrencies);
        const otherYear = chance(0.5) ? String(Number(year) - 1) : String(Number(year) + 1);
        papers.push(makePaper({
          currency, totalMinor: magnitude().toString(), date: `${otherYear}-${pick(MONTHS)}-${String(int(1, 28)).padStart(2, '0')}`,
          moneyDirection: pick(WAYS),
        }));
        stats.outOfYear += 1;
      }

      const problems: Book['problems'] = chance(0.15)
        ? [{ id: 1_000_000 + index, name: `unreadable-${index}.pdf`, reason: pick(['damaged', 'newer', 'unread'] as const) }]
        : [];
      const book: Book = { today: `${year}-12-15`, papers, doubles, problems };
      const whereBook = `book ${index + 1} of ${BOOKS}`;
      const rules = rulesOf(book);
      const datedPaperIds = new Set(book.papers.filter((p) => p.date).map((p) => p.id));

      for (const way of WAYS) {
        const expectedMonths = new Map<string, ExpectedTotals>();
        const views = new Map<string, View>();
        for (const m of MONTHS) {
          const month = `${year}-${m}`;
          const view = rules.view(month, way);
          views.set(month, view);
          expectedMonths.set(month, view.totals);
        }
        const expectedYear = rules.year(year, way);
        for (const m of MONTHS) {
          const month = `${year}-${m}`;
          const view = views.get(month)!;
          const where = `${whereBook}, ${month}, ${way}`;
          const of = monthBook(book, month, way);
          assertTotals(of.totals, view.totals, where);
          if (sortedIds(of.lines.map((p) => p.id)) !== sortedIds(view.lines.map((p) => p.id))) {
            throw new Error(`${where}: lines were [${sortedIds(of.lines.map((p) => p.id))}] not [${sortedIds(view.lines.map((p) => p.id))}]`);
          }
          if (sortedIds(of.waiting.map((p) => p.id)) !== sortedIds(view.waiting)) {
            throw new Error(`${where}: waiting was [${sortedIds(of.waiting.map((p) => p.id))}] not [${sortedIds(view.waiting)}]`);
          }
          for (const [currency, total] of view.totals) {
            currencyEntries[currency] = (currencyEntries[currency] ?? 0) + 1;
            if (total.minor < 0n) stats.negativeTotals += 1;
            if (total.doubtful) stats.doubtfulTotals += 1;
          }
          if (view.totals.size > 1) stats.multiCurrencyMonths += 1;
        }
        checkYearSheet(book, year, way, expectedYear, expectedMonths, `${whereBook}, ${way}`);

        const withLines = MONTHS.map((m) => `${year}-${m}`).filter((month) => views.get(month)!.lines.length > 0);
        const sampleMonth = withLines.length ? withLines[(index + (way === 'out' ? 0 : 1)) % withLines.length]! : `${year}-01`;
        const layout = (index + (way === 'out' ? 0 : 1)) % 3 === 0 ? 'drawer' : (index + (way === 'out' ? 0 : 1)) % 3 === 1 ? 'shop' : 'list';
        const sample = views.get(sampleMonth)!;
        const rows = monthSheet(book, sampleMonth, way, layout, false);
        const whereSample = `${whereBook}, ${sampleMonth}, ${way}, ${layout}`;
        assertTotals(monthBook(book, sampleMonth, way).totals, sample.totals, whereSample);
        assertSheetTotals(rows, sample.totals, { kind: 'month' }, whereSample);
        if (layout !== 'list') assertGroups(rows, sample.lines, layout, whereSample);
        assertFolded(monthBook(book, sampleMonth, way), rules.foldedByChosen, whereSample);

        // The comparison's two exact sides and its waiting count.
        const prev = previousMonth(sampleMonth);
        const before = rules.view(prev, way);
        const compared = compare(book, sampleMonth, way);
        const currencies = new Set([...sample.totals.keys(), ...before.totals.keys()]);
        const got = compared.changes
          .map((change) => `${change.currency}:${change.now === null ? '-' : change.now.toString()}/${change.before === null ? '-' : change.before.toString()}`)
          .sort()
          .join(' | ');
        const want = [...currencies]
          .map((currency) => `${currency}:${sample.totals.get(currency)?.minor.toString() ?? '-'}/${before.totals.get(currency)?.minor.toString() ?? '-'}`)
          .sort()
          .join(' | ');
        if (got !== want) throw new Error(`${whereSample} compare: expected ${want}, got ${got}`);
        const waitingBefore = before.waiting.filter((id) => datedPaperIds.has(id)).length;
        if (compared.waitingBefore !== waitingBefore) throw new Error(`${whereSample}: waiting before ${compared.waitingBefore}, expected ${waitingBefore}`);
      }
    }

    expect(usedCurrencies.size).toBe(ALL_CURRENCIES.length);
    expect([...usedCurrencies].sort()).toEqual([...ALL_CURRENCIES].sort());
    expect(Object.keys(currencyEntries).sort()).toEqual([...ALL_CURRENCIES].sort());
    expect(Object.values(currencyEntries).every((n) => n > 100)).toBe(true);
    expect(stats.negativeTotals).toBeGreaterThanOrEqual(BOOKS);
    expect(stats.doubtfulTotals).toBeGreaterThan(0);
    expect(stats.multiCurrencyMonths).toBeGreaterThan(0);
    expect(stats.sameGroups).toBeGreaterThanOrEqual(BOOKS);
    expect(stats.noCountableGroups).toBeGreaterThan(0);
    expect(stats.fallbackGroups).toBeGreaterThan(0);
    expect(stats.openGroups).toBeGreaterThan(0);
    expect(stats.differentGroups).toBeGreaterThan(0);
    expect(stats.unlinkedCopies).toBe(BOOKS);
    expect(stats.noDates).toBeGreaterThanOrEqual(BOOKS);
    expect(stats.noDirections).toBeGreaterThanOrEqual(BOOKS);
    expect(stats.missingAmounts).toBeGreaterThanOrEqual(BOOKS);
    expect(stats.missingCurrencies).toBeGreaterThanOrEqual(BOOKS);
    expect(stats.amountsToCheck).toBeGreaterThanOrEqual(BOOKS);
    expect(stats.oddPlaces).toBeGreaterThan(0);
    expect(stats.hugePositives).toBe(BOOKS);
    expect(stats.hugeNegatives).toBeGreaterThan(0);
    expect(stats.outOfYear).toBeGreaterThan(0);
    expect(stats.foldedAcrossMonths).toBeGreaterThan(0);
  }, 60_000);
});
