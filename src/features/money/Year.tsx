// Twelve receipts side by side: a longer one means more. The same numbers are offered as a table.
import { useState } from 'react';
import type { MoneyData } from '../../lib/ipc';
import { formatMoney, formatNumber } from './money';
import { HIDDEN } from './Receipt';
import { blocks, MONTHS } from './totals';

interface Props {
  data: MoneyData;
  year: string;
  way: 'out' | 'in';
  hidden: boolean;
  onMonth: (month: string) => void;
}

export function Year({ data, year, way, hidden, onMonth }: Props) {
  const [picked, setPicked] = useState<string | null>(null);
  const [table, setTable] = useState(false);
  const months = MONTHS.map((name, i) => {
    const month = `${year}-${String(i + 1).padStart(2, '0')}`;
    return { name, month, blocks: blocks(data, month, way) };
  });
  const used = months.flatMap((m) => m.blocks.flatMap((b) => b.papers.map(() => b.currency)));
  const times = (code: string) => used.filter((c) => c === code).length;
  const currencies = [...new Set(used)].sort((a, b) => times(b) - times(a));
  const currency = picked && currencies.includes(picked) ? picked : currencies[0];
  if (!currency) {
    return (
      <section className="year">
        <p className="year-none">{way === 'in' ? 'No money-in papers' : 'No papers with a currency'} dated {year}.</p>
      </section>
    );
  }
  const rows = months.map((m) => {
    const block = m.blocks.find((b) => b.currency === currency);
    return { ...m, total: block?.total ?? 0n, count: block?.papers.length ?? 0, unsure: !!block?.unsure };
  });
  // Refunds can make a month negative; its receipt is then as short as an empty one.
  const max = rows.reduce((most, r) => (r.total > most ? r.total : most), 1n);
  const wide = rows.some((r) => r.count > 0 && formatNumber(r.total, currency).length > 9);
  const say = (total: bigint) => (hidden ? HIDDEN : formatMoney(total, currency));
  const papers = (n: number) => (n === 1 ? '1 paper' : `${n} papers`);
  return (
    <section className="year" aria-label={`${year} in ${currency}`}>
      <div className="year-head">
        <h2>{year} in {currency}. A longer receipt means more {way === 'in' ? 'money in' : 'spent'}.</h2>
        {currencies.length > 1 && (
          <div className="seg" role="group" aria-label="Currency">
            {currencies.map((c) => (
              <button type="button" key={c} aria-pressed={c === currency} onClick={() => setPicked(c)}>{c}</button>
            ))}
          </div>
        )}
        <button type="button" className="tb" aria-pressed={table} onClick={() => setTable(!table)}>Show as table</button>
      </div>
      {table ? (
        <table>
          <thead>
            <tr><th scope="col">Month</th><th scope="col">{currency}</th><th scope="col">Papers</th></tr>
          </thead>
          <tbody>
            {rows.map((r) => (
              <tr key={r.month}>
                <th scope="row"><button type="button" className="quiet-link" onClick={() => onMonth(r.month)}>{r.name}</button></th>
                <td>{say(r.total)}{r.unsure && ' *'}</td>
                <td>{r.count}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <div className="year-room">
          <ol className="year-strips" data-wide={wide || undefined}>
            {rows.map((r) => (
              <li key={r.month}>
                <button type="button" onClick={() => onMonth(r.month)}
                  aria-label={`${r.name}, ${hidden ? 'amount hidden' : say(r.total)}, ${papers(r.count)}${r.unsure ? ', includes a possible double' : ''}`}>
                  <span className="year-rail">
                    <span className={`year-strip${r.count ? '' : ' none'}`}
                      style={{ height: r.count ? `${24 + Number(((r.total > 0n ? r.total : 0n) * 276n) / max)}px` : '10px' }} />
                  </span>
                  <b>{r.name.slice(0, 3)}</b>
                  <span className="year-amount">{r.count ? (hidden ? HIDDEN : <span className="year-number">{formatNumber(r.total, currency)}</span>) : '–'}{r.unsure && ' *'}</span>
                </button>
              </li>
            ))}
          </ol>
        </div>
      )}
      {rows.some((r) => r.unsure) && <p className="year-none">* Includes a possible double.</p>}
    </section>
  );
}
