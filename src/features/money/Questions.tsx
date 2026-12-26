// What only the person can answer, on slips of paper beside the receipt.
import { useId } from 'react';
import type { MoneyData, MoneyPaper, PossibleDouble } from '../../lib/ipc';
import { COMMON, currencyName, formatMoney, formatNumber } from './money';
import { OtherCurrency } from './MoneyMenu';
import { dayOf, HIDDEN } from './Receipt';
import { counted, shopOf } from './totals';

export function questions(data: MoneyData, month: string, way: 'out' | 'in') {
  const here = (p: MoneyPaper) => p.moneyDirection === way && (!p.date || p.date.startsWith(month));
  return {
    currency: counted(data).filter((p) => !p.currency && here(p)),
    doubles: data.doubles.filter((d) => !d.decision && data.papers.some((p) => d.ids.includes(p.id) && p.moneyDirection === way && p.date?.startsWith(month))),
  };
}

/** The currencies this folder already uses come first, then a few common ones. */
function offered(data: MoneyData) {
  const used = data.papers.flatMap((p) => (p.currency ? [p.currency] : []));
  return [...new Set([...used, ...COMMON])].slice(0, 4);
}

interface Props {
  data: MoneyData;
  month: string;
  way: 'out' | 'in';
  hidden: boolean;
  onCurrency: (paper: MoneyPaper, currency: string) => void;
  onDouble: (double: PossibleDouble, decision: 'same' | 'different') => void;
  onLook: (id: number) => void;
}

export function Questions({ data, month, way, hidden, onCurrency, onDouble, onLook }: Props) {
  const id = useId();
  const asked = questions(data, month, way);
  if (!asked.currency.length && !asked.doubles.length) return null;
  const codes = offered(data);
  // Three slips at a time: an answered one makes room for the next.
  const shown = asked.currency.slice(0, 3);
  const later = asked.currency.length - shown.length;
  return (
    <section className="asks" aria-label="Questions for you">
      <h2 className="side-title">Waiting for your answer</h2>
      {asked.doubles.map((double) => {
        const papers = double.ids.flatMap((pid) => data.papers.filter((p) => p.id === pid));
        const titleId = `${id}-double-${double.countId}`;
        return (
          <article className="ask" key={double.countId} tabIndex={-1} role="article" aria-labelledby={titleId}>
            <h3 id={titleId}>Is this one payment?</h3>
            <p>{double.reason}</p>
            <ul>
              {papers.map((p) => (
                <li key={p.id}>
                  <button type="button" aria-label={`Look at the ${p.docKind} from ${shopOf(p)}, ${dayOf(p)}`} onClick={() => onLook(p.id)}>
                    <span>{dayOf(p)} · {p.docKind === 'unknown' ? 'payment' : p.docKind}</span>
                    <span>{hidden ? HIDDEN : p.currency ? formatMoney(BigInt(p.totalMinor), p.currency) : formatNumber(BigInt(p.totalMinor), null)}</span>
                  </button>
                </li>
              ))}
            </ul>
            <div className="ask-row">
              <button type="button" className="secondary" onClick={() => onDouble(double, 'same')}>Yes, count it once</button>
              <button type="button" className="secondary" onClick={() => onDouble(double, 'different')}>No, {papers.length} payments</button>
            </div>
          </article>
        );
      })}
      {shown.map((p) => {
        const titleId = `${id}-currency-${p.id}`;
        return (
          <article className="ask" key={p.id} tabIndex={-1} role="article" aria-labelledby={titleId}>
            <h3 id={titleId}>Which currency?</h3>
            <p>
              <button type="button" className="ask-paper" onClick={() => onLook(p.id)}>{shopOf(p)}, {dayOf(p)}</button> says{' '}
              <b className="mono">{hidden ? HIDDEN : formatNumber(BigInt(p.totalMinor), null)}</b> and names no currency.
            </p>
            <div className="ask-row" role="group" aria-label={`Currency for ${shopOf(p)}`}>
              {codes.map((code) => (
                <button type="button" className="ask-code" key={code} aria-label={currencyName(code)} title={currencyName(code)} onClick={() => onCurrency(p, code)}>
                  {code}
                </button>
              ))}
            </div>
            <OtherCurrency onPick={(code) => onCurrency(p, code)} />
          </article>
        );
      })}
      {later > 0 && <p className="asks-more">{later} more after {shown.length === 1 ? 'this one' : 'these'}.</p>}
    </section>
  );
}
