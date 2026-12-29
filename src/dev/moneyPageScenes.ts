// Made-up papers and a made-up core for the Money page of 0.4. Every name is invented.
import type { DocKind, MoneyDirection, MoneySetChanges, Shelf } from '../lib/ipc';
import type { Book, BookPaper, MoneyCore } from '../features/moneypage/core';
import { formatMoney, formatNumber } from '../features/money/money';
import { fake, type FakePaper } from './papers';

interface Extra {
  currency?: string | null;
  way?: MoneyDirection | null;
  check?: boolean;
  kind?: DocKind;
}

type Row = [date: string | null, store: string, type: string, minor: string | null, extra?: Extra];

const DRAWERS: Record<string, Shelf> = { Utilities: 'Bills', Internet: 'Bills', Medicine: 'Medical', 'Payment received': 'Important', Payslip: 'Important' };

const ORDINARY: Row[] = [
  ['2026-02-14', 'Lantern Books', 'Home', '84000'], ['2026-05-02', 'Sari Mart Luntian', 'Groceries', '212050'],
  ['2026-08-19', 'Sari Mart Luntian', 'Groceries', '64250'], ['2026-09-06', 'Fibra Loma', 'Internet', '169900'],
  ['2026-10-11', 'Sari Mart Luntian', 'Groceries', '218475'], ['2026-10-24', 'Maison Verlet', 'Eating out', '4250', { currency: 'EUR' }],
  ['2026-11-04', 'Sari Mart Luntian', 'Groceries', '305120'], ['2026-11-06', 'Fibra Loma', 'Internet', '169900'],
  ['2026-11-09', 'Hilltop Power', 'Utilities', '211300'], ['2026-11-14', 'Pineridge Outfitters', 'Home', '5899', { currency: 'USD' }],
  ['2026-11-28', 'Botica Dalisay', 'Medicine', '47250'],
  ['2026-12-02', 'Sari Mart Luntian', 'Groceries', '247350'],
  ['2026-12-03', 'Reelbox', 'Subscriptions', '1100', { currency: 'USD' }],
  ['2026-12-06', 'Fibra Loma', 'Internet', '169900'],
  ['2026-12-08', 'Atelier Cloud', 'Subscriptions', '499', { currency: 'EUR' }],
  ['2026-12-10', 'Hilltop Power', 'Utilities', '184000', { kind: 'bill' }],
  ['2026-12-12', 'Hilltop Power', 'Utilities', '184000', { kind: 'unknown' }],
  ['2026-12-12', 'Hilltop Power', 'Utilities', '184000'],
  ['2026-12-13', 'Sari Mart Luntian', 'Groceries', '132890'],
  ['2026-12-15', 'Botica Dalisay', 'Medicine', '59875'],
  ['2026-12-17', 'Pineridge Outfitters', 'Home', '3450', { currency: 'USD' }],
  ['2026-12-19', 'Maison Verlet', 'Eating out', '6840', { currency: 'EUR' }],
  ['2026-12-20', 'Sari Mart Luntian', 'Groceries', '-12500'],
  ['2026-12-21', 'Kopi Alon', 'Eating out', '28500'],
  ['2026-12-18', 'Corner Hardware Uno', 'Home', '125000', { currency: null }],
  ['2026-12-22', 'Quay Fish Stall', 'Groceries', null, { currency: null }],
  ['2026-12-09', 'Northgate Water', 'Utilities', '59050', { check: true }],
  ['2026-11-14', 'Barrio Studio', 'Payslip', '1850000', { way: 'in' }],
  ['2026-12-14', 'Barrio Studio', 'Payslip', '1850000', { way: 'in' }],
  ['2026-12-21', 'Tala Freelance Co.', 'Payment received', '45000', { currency: 'USD', way: 'in' }],
];

const CURRENCIES: Row[] = [
  ['2026-12-02', 'Sari Mart Luntian', 'Groceries', '247350'],
  ['2026-12-04', 'Hoshi Stationery', 'Home', '12800', { currency: 'JPY' }],
  ['2026-12-07', 'Hoshi Stationery', 'Home', '-4500', { currency: 'JPY' }],
  ['2026-12-09', 'Dune Road Pharmacy', 'Medicine', '12750', { currency: 'KWD' }],
  ['2026-12-11', 'Maison Verlet', 'Eating out', '6840', { currency: 'EUR' }],
  ['2026-12-17', 'Pineridge Outfitters', 'Home', '3450', { currency: 'USD' }],
  ['2026-11-19', 'Maison Verlet', 'Eating out', '5200', { currency: 'EUR' }],
  ['2026-11-20', 'Hoshi Stationery', 'Home', '9000', { currency: 'JPY' }],
];

const LARGE: Row[] = [
  ['2026-12-04', 'Northlight Shipyard and Marine Supply Company of the Southern Harbour', 'Home', '922337203685477580'],
  ['2026-12-09', 'Lantern Books', 'Home', '98765432109', { currency: 'JPY' }],
  ['2026-12-11', 'Quay Hardware', 'Home', '-123456789012', { currency: 'KWD' }],
  ['2026-11-11', 'Quay Hardware', 'Home', '1'],
];

const long = (): Row[] => {
  const shops = ['Sari Mart Luntian', 'Kopi Alon', 'Botica Dalisay', 'Lantern Books', 'Corner Shop', 'Quay Hardware'];
  return Array.from({ length: 2000 }, (_, i) => [
    `2026-12-${String((i % 28) + 1).padStart(2, '0')}`, shops[i % shops.length]!, ['Groceries', 'Utilities', 'Medicine'][i % 3]!,
    String(1000 + ((i * 7919) % 90000)), i % 11 === 0 ? { currency: 'USD' } : undefined,
  ]);
};

/** The book, its pictures, and a core that changes only this memory. */
export function demo(rows: Row[], today = '2026-12-23') {
  const pictures: FakePaper[] = [];
  const papers: BookPaper[] = rows.map(([date, store, type, minor, extra = {}], i) => {
    const id = 7000 + i;
    const drawer = DRAWERS[type] ?? 'Receipts';
    const kind: DocKind = extra.kind ?? (drawer === 'Bills' ? 'bill' : 'receipt');
    const currency = extra.currency === undefined ? 'PHP' : extra.currency;
    const picture = fake(id, kind === 'bill' ? 'bill' : 'receipt', { store, item: type.toLowerCase(), date: date ?? '2026-12-01' });
    picture.view = { ...picture.view, shelf: drawer, date, store, item: type.toLowerCase(), state: 'filed', path: `filed/${id}.${picture.view.ext}` };
    picture.total = minor === null ? '' : currency ? formatMoney(BigInt(minor), currency) : formatNumber(BigInt(minor), null);
    pictures.push(picture);
    return {
      id, date, store, item: type.toLowerCase(), type, drawer, docKind: kind, totalMinor: minor, currency,
      moneyDirection: extra.way === undefined ? 'out' : extra.way, amountNeedsCheck: !!extra.check,
    };
  });
  const same = papers.filter((p) => p.store === 'Hilltop Power' && p.totalMinor === '184000');
  const book: Book = {
    today,
    papers,
    problems: [],
    doubles: same.length > 1
      ? [{ ids: same.map((p) => p.id), countId: same.at(-1)!.id, reason: 'Same shop, amount and reference HP-4471: a bill, a payment and a receipt.', decision: null }]
      : [],
  };

  const before = new Map<number, { paper: BookPaper; key: string | null; remembered?: 'in' | 'out' }>();
  const remembered = new Map<string, 'in' | 'out'>();
  const shopKey = (raw: string | null) => {
    if (!raw) return null;
    const words = raw.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase()
      .replace(/[^\p{L}\p{N}]+/gu, ' ').trim().split(/\s+/).filter(Boolean);
    while (words.length && ['inc', 'corp', 'store'].includes(words[words.length - 1]!)) words.pop();
    return words.join(' ') || null;
  };
  const REFUND_TITLE_LINES: string[][] = [
    ['refund'], ['refund', 'receipt'], ['refund', 'slip'], ['return', 'receipt'], ['return', 'slip'],
    ['credit', 'note'], ['credit', 'memo'], ['credit', 'adjustment'], ['cash', 'back'], ['cashback'],
    ['reversal'], ['chargeback'],
  ];
  const REFUND_POLICY_WORDS = new Set([
    'no', 'not', 'non', 'never', 'without', 'after', 'bawal', 'walang', 'hindi', 'policy', 'policies',
    'accepted', 'accept', 'processed', 'please', 'returnable', 'refundable', 'within', 'days', 'day',
    'weeks', 'week', 'months', 'month', 'years', 'year',
  ]);
  const REFUND_AMOUNT_WORDS = new Set([
    'total', 'amount', 'amt', 'due', 'sum', 'payable', 'refunded', 'issued', 'paid', 'tender',
  ]);
  const REFUND_STATUS_WORDS = new Set([
    'refunded', 'reversed', 'reversal', 'reversals', 'chargeback', 'chargebacks', 'returned',
  ]);
  const REFUND_WORDS = /\b(refunds?|refunded|refunding|returns?|returned|reimburse(?:d|ment)?|reembolso|reembolsado|reembolsar|devuelto|devuelta|devolucion|rembourse|remboursee|remboursement|erstattet|erstattung|ruckerstattet|ruckerstattung|rimborso|rimborsato|restituito|devolvido|devolvida|terugbetaling|terugbetaald|zwrot|zwrocono|refundacja|kembalikan|pengembalian|retourne|retournee|reintegro|reintegrado|返金|返金済|払戻|払戻し|払い戻し|환불|반품|คืนเงิน|استرداد|возврат|возвращено|返還|退款|退还|退回|반환|คืน)\b/iu;
  const namesRefundReturnOrReversal = (text: string, direction: MoneyDirection | null) => {
    for (const line of text.split(/\r?\n/)) {
      const words = line.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase()
        .split(/[^\p{L}\p{N}]+/u).filter(Boolean);
      if (!words.length) continue;
      const title = REFUND_TITLE_LINES.some((phrase) =>
        words.length === phrase.length && phrase.every((word, index) => words[index] === word));
      if (title) return true;
      const policy = words.some((word) => REFUND_POLICY_WORDS.has(word)
        || word.startsWith('nonrefund') || word.startsWith('nonreturn'));
      if (!policy && REFUND_WORDS.test(words.join(' '))) {
        const hasAmount = /\d/.test(line);
        if (hasAmount || words.some((word) => REFUND_AMOUNT_WORDS.has(word))) return true;
      }
      if (!policy && words.some((word) => REFUND_STATUS_WORDS.has(word))) return true;
    }
    return direction === 'in';
  };
  const downloads: string[] = [];
  /** A browser download stands in for the system Save dialog. */
  const download = (name: string, text: string) => {
    const link = document.createElement('a');
    link.href = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
    link.download = name;
    link.click();
    downloads.push(name);
    return Promise.resolve(name);
  };
  const core: MoneyCore = {
    book: () => Promise.resolve(structuredClone(book)),
    set: async (id: number, changes: MoneySetChanges) => {
      const p = book.papers.find((x) => x.id === id)!;
      const key = shopKey(p.store);
      const words = `${p.store ?? ''}\n${p.item ?? ''}`;
      const eligible = !!key && (p.docKind === 'receipt' || p.docKind === 'bill')
        && !namesRefundReturnOrReversal(words, p.moneyDirection);
      const directionEdit = changes.moneyDirection === 'in' || changes.moneyDirection === 'out'
        ? changes.moneyDirection
        : null;
      const previous = key ? remembered.get(key) : undefined;
      before.set(id, { paper: { ...p }, key, remembered: previous });
      if (eligible && directionEdit) remembered.set(key!, directionEdit);
      if (typeof changes.totalMinor === 'string') Object.assign(p, { totalMinor: changes.totalMinor, amountNeedsCheck: false });
      if (changes.currency !== undefined) p.currency = changes.currency;
      if (changes.moneyDirection) p.moneyDirection = changes.moneyDirection;
      const name = (p.store ?? '').trim();
      const directionSaved = eligible && name
        && (directionEdit === 'in' || (directionEdit === 'out' && previous === 'in'))
        ? { direction: directionEdit, name }
        : undefined;
      return { docKind: p.docKind, money: null, ...(directionSaved ? { directionSaved } : {}) };
    },
    undo: async (id) => {
      const saved = before.get(id);
      if (!saved) return;
      Object.assign(book.papers.find((x) => x.id === id)!, saved.paper);
      if (saved.key) {
        if (saved.remembered) remembered.set(saved.key, saved.remembered);
        else remembered.delete(saved.key);
      }
    },
    decide: async (ids, decision) => void (book.doubles.find((d) => d.ids.join() === ids.join())!.decision = decision),
    saveCsv: (name, rows) => download(name, rows.map((row) => row.join(',')).join('\r\n')),
  };
  return { core, pictures };
}

/** A month with a paper that says neither paid nor received, and two whose records can't be used. */
function troubled() {
  const made = demo([...ORDINARY, ['2026-12-16', 'Padala Express', 'Transfer', '150000', { way: null }]]);
  const read = made.core.book;
  made.core.book = () =>
    read().then((book) => ({
      ...book,
      problems: [
        { id: 7000, name: '2026-12-03 Lantern Books receipt with a rather long name.jpg', reason: 'damaged' },
        { id: 7001, name: 'hilltop-power.pdf', reason: 'newer' },
      ],
    }));
  return made;
}

export interface MoneyPageScene {
  title: string;
  make: () => ReturnType<typeof demo>;
  /** Keys pressed and things clicked once the page is up. */
  then?: (keys: (key: string) => void, click: (selector: string) => void) => void;
}

const scene = (title: string, rows: () => Row[] = () => ORDINARY, then?: MoneyPageScene['then']): MoneyPageScene => ({ title, make: () => demo(rows()), then });

export const MONEYPAGE_SCENES: Record<string, MoneyPageScene> = {
  moneypage: scene('Money page, a month'),
  'moneypage-currencies': scene('Money page, five currencies', () => CURRENCIES),
  'moneypage-large': scene('Money page, very large amounts', () => LARGE),
  'moneypage-long': scene('Money page, 2,000 papers', long),
  'moneypage-year': scene('Money page, the year', () => ORDINARY, (key) => key('y')),
  'moneypage-year-large': scene(
    'Money page, the year with the largest amounts',
    () => ['01', '02', '03', '04', '05', '06', '07', '08', '09', '10', '11', '12'].map(
      (month) => [`2026-${month}-15`, 'Corner Shop', 'Home', '123456789'],
    ),
    (key) => key('y'),
  ),
  'moneypage-empty': scene('Money page, an empty month', () => ORDINARY, (key) => key('ArrowRight')),
  'moneypage-new': scene('Money page, first use', () => []),
  'moneypage-one': scene('Money page, one paper', () => [['2026-12-21', 'Kopi Alon', 'Eating out', '28500']]),
  'moneypage-settle': scene('Money page, settling', () => ORDINARY, (key) => key('s')),
  'moneypage-paper': scene('Money page, a paper brought out', () => ORDINARY, (_, click) => click('[data-line="paper:7023"]')),
  'moneypage-shop': scene('Money page, by shop', () => ORDINARY, (_, click) => click('[aria-label="Group the month"] button:nth-child(3)')),
  'moneypage-drawer': scene('Money page, by drawer', () => ORDINARY, (_, click) => click('[aria-label="Group the month"] button:nth-child(2)')),
  'moneypage-problems': { title: 'Money page, papers that could not be read', make: troubled },
  'moneypage-covered': scene('Money page, amounts covered', () => ORDINARY, (key) => key('h')),
};
