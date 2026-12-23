// What prints on a receipt. Totals are kept per currency and never added together.
import type { MoneyData, MoneyPaper } from '../../lib/ipc';

export interface Line {
  key: string;
  label: string;
  minor: bigint;
  papers: MoneyPaper[];
}

export interface TypeLine extends Line {
  shops: Line[];
}

export interface CurrencyBlock {
  currency: string;
  types: TypeLine[];
  total: bigint;
  papers: MoneyPaper[];
  /** Some of this total is still waiting for "is this one payment?". */
  unsure: boolean;
}

const sum = (papers: MoneyPaper[]) => papers.reduce((total, p) => total + BigInt(p.totalMinor), 0n);

export const shopOf = (p: MoneyPaper) => p.store?.trim() || p.item?.trim() || 'No shop name';

/** Papers that count: once the person says a group is one payment, only one of it does. */
export function counted(data: MoneyData): MoneyPaper[] {
  const dropped = new Set(data.doubles.filter((d) => d.decision === 'same').flatMap((d) => d.ids.filter((id) => id !== d.countId)));
  return data.papers.filter((p) => p.moneyDirection !== 'notPayment' && !dropped.has(p.id));
}

function group(papers: MoneyPaper[], by: (p: MoneyPaper) => string): [string, MoneyPaper[]][] {
  const out = new Map<string, MoneyPaper[]>();
  for (const p of papers) out.set(by(p), [...(out.get(by(p)) ?? []), p]);
  return [...out];
}

const larger = (a: Line, b: Line) => (a.minor === b.minor ? a.label.localeCompare(b.label) : a.minor > b.minor ? -1 : 1);

export function blocks(data: MoneyData, month: string, way: 'out' | 'in'): CurrencyBlock[] {
  const unsure = new Set(data.doubles.filter((d) => !d.decision).flatMap((d) => d.ids));
  const here = counted(data).filter((p) => p.currency && p.moneyDirection === way && p.date?.startsWith(month));
  return group(here, (p) => p.currency!)
    .map(([currency, papers]) => ({
      currency,
      papers,
      total: sum(papers),
      unsure: papers.some((p) => unsure.has(p.id)),
      types: group(papers, (p) => p.type?.trim() || 'Other')
        .map(([label, of]) => ({
          key: `${currency}/${label}`, label, minor: sum(of), papers: of,
          shops: group(of, shopOf)
            .map(([shop, from]) => ({ key: `${currency}/${label}/${shop}`, label: shop, minor: sum(from), papers: from }))
            .sort(larger),
        }))
        .sort(larger),
    }))
    // The currency used on the most papers prints first.
    .sort((a, b) => b.papers.length - a.papers.length || a.currency.localeCompare(b.currency));
}

export const addMonths = (month: string, by: number) => {
  const [year, m] = month.split('-').map(Number);
  const at = year! * 12 + m! - 1 + by;
  return `${Math.floor(at / 12)}-${String((at % 12) + 1).padStart(2, '0')}`;
};

export const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
export const monthName = (month: string) => `${MONTHS[Number(month.slice(5)) - 1]} ${month.slice(0, 4)}`;

export const firstMonth = (data: MoneyData) =>
  data.papers.reduce<string | null>((first, p) => (p.date && (!first || p.date.slice(0, 7) < first) ? p.date.slice(0, 7) : first), null);
