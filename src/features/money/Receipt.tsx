// The month, printed as one long till receipt.
import type { ReactNode } from 'react';
import type { MoneyData, MoneyPaper, PossibleDouble } from '../../lib/ipc';
import { formatDate } from '../desk/format';
import { currencyName, formatMoney, formatNumber } from './money';
import { blocks, counted, firstMonth, monthName, shopOf, type Line } from './totals';

const MARK = 'M17 12L22 18L27 12L32 18L37 12L42 18L47 12L47 52.5L17 82.5ZM21.5 87L51.5 57L76 57L76 87ZM79 53.5a4.5 4.5 0 0 1 9 0v37a4.5 4.5 0 0 1-9 0ZM53 12h32a3 3 0 0 1 3 3v24a3 3 0 0 1-3 3H53a3 3 0 0 1-3-3V15a3 3 0 0 1 3-3ZM57 20v5h24v-5ZM57 30v5h17v-5Z';

export const HIDDEN = '•••';

export interface Answered {
  id: number;
  name: string;
  currency: string;
}

interface Props {
  data: MoneyData;
  month: string;
  way: 'out' | 'in';
  hidden: boolean;
  chosen: string | null;
  answered: Answered[];
  /** Questions waiting beside the receipt. */
  waiting: number;
  onLine: (line: Line) => void;
  onQuestions: () => void;
  onUndoCurrency: (id: number) => void;
  onUndoDouble: (double: PossibleDouble) => void;
  onAbout: () => void;
}

export function Receipt(props: Props) {
  const { data, month, way, hidden, chosen, answered, waiting, onLine, onQuestions, onUndoCurrency, onUndoDouble, onAbout } = props;
  const found = blocks(data, month, way);
  const here = counted(data).filter((p) => p.moneyDirection === way && p.date?.startsWith(month));
  const unasked = here.filter((p) => !p.currency);
  const undated = counted(data).filter((p) => !p.date && p.moneyDirection === way && p.currency);
  const byId = new Map(data.papers.map((p) => [p.id, p]));
  const first = firstMonth(data);
  const decided = data.doubles.filter((d) => d.decision && d.ids.some((id) => byId.get(id)?.date?.startsWith(month) && byId.get(id)?.moneyDirection === way));
  const money = (minor: bigint, currency: string) => (hidden ? HIDDEN : formatMoney(minor, currency));
  const number = (minor: bigint, currency: string | null) => (hidden ? HIDDEN : formatNumber(minor, currency));

  const line = (of: Line, label: ReactNode, amount: string, spoken: string, className: string) => (
    <button key={of.key} type="button" className={`rc-line ${className}`} data-line={of.key} aria-pressed={chosen === of.key}
      aria-label={`${spoken}, ${hidden ? 'amount hidden' : amount}. ${of.papers.length === 1 ? 'Show the paper' : `Show ${of.papers.length} papers`}`}
      onClick={() => onLine(of)}>
      <span>{label}</span>
      <span className="rc-amount">{amount}</span>
    </button>
  );
  const single = (p: MoneyPaper): Line => ({ key: `paper/${p.id}`, label: shopOf(p), minor: BigInt(p.totalMinor), papers: [p] });

  return (
    <div className="rc-lift">
      <article className="rc" role="article" aria-label={`${way === 'in' ? 'Money in' : 'Spending'}, ${monthName(month)}`}>
        <header className="rc-head">
          <svg viewBox="13 8 81 91" width="30" height="34" aria-hidden="true"><path fill="currentColor" fillRule="evenodd" d={MARK} /></svg>
          <p className="rc-brand">Ligpit</p>
          <p>{way === 'in' ? 'Money in' : 'Spending'} · {monthName(month)}</p>
          <p className="rc-dim">From papers you filed. Nothing else.</p>
        </header>
        <hr />
        {waiting > 0 && (
          <button type="button" className="rc-slip" onClick={onQuestions}>
            {waiting === 1 ? '1 question for you' : `${waiting} questions for you`}
          </button>
        )}
        {!here.length && (
          <div className="rc-blank">
            <p>{way === 'in' ? 'No money-in papers' : 'No papers'} dated {monthName(month)}.</p>
            <p className="rc-dim">
              {first && month < first ? `Your first filed paper is from ${monthName(first)}.` : 'Drop a receipt or bill in this window. It prints here once it’s filed.'}
            </p>
          </div>
        )}
        {found.length > 0 && (
          <>
            <div role="group" aria-label={way === 'in' ? 'What came in' : 'Where it went'}>
              {found.map((block) => (
                <div className="rc-sum" key={block.currency}>
                  <p className="rc-row">
                    <span>{currencyName(block.currency)}</span>
                    <span>{money(block.total, block.currency)}{block.unsure && <span aria-hidden="true"> *</span>}</span>
                  </p>
                  <p className="rc-dim">
                    {block.types.length > 1 ? 'Most on ' : 'All on '}{block.types[0]!.label}
                    {block.types.length > 1 && `, ${money(block.types[0]!.minor, block.currency)}`}
                  </p>
                </div>
              ))}
            </div>
            <hr />
          </>
        )}
        {found.map((block, i) => (
          <section key={block.currency} aria-label={currencyName(block.currency)}>
            {i > 0 && <hr />}
            <h2 className="rc-row rc-dim"><span>{currencyName(block.currency)}</span><span>{block.currency}</span></h2>
            {block.types.map((type) => (
              <div key={type.key}>
                {line(type, type.label, money(type.minor, block.currency), type.label, 'rc-type')}
                {type.shops.map((shop) =>
                  line(shop, shop.papers.length > 1 ? `${shop.label} ×${shop.papers.length}` : shop.label, number(shop.minor, block.currency),
                    shop.papers.every((p) => BigInt(p.totalMinor) < 0n) ? `${shop.label}, refund` : shop.label, 'rc-shop'),
                )}
              </div>
            ))}
            {line(
              { key: `${block.currency}/total`, label: 'Total', minor: block.total, papers: block.papers },
              <>TOTAL {block.currency}{block.unsure && <span aria-hidden="true"> *</span>}</>,
              money(block.total, block.currency),
              `Total in ${currencyName(block.currency)}${block.unsure ? ', includes a possible double' : ''}`,
              'rc-total',
            )}
            {block.unsure && <p className="rc-note">* Includes a possible double. It is counted each time until you answer.</p>}
          </section>
        ))}
        {(unasked.length > 0 || answered.length > 0 || decided.length > 0) && <hr />}
        {unasked.length > 0 && (
          <section aria-label="Not in any total">
            <h2 className="rc-row rc-dim"><span>No currency yet, not in any total</span></h2>
            {unasked.map((p) => line(single(p), shopOf(p), number(BigInt(p.totalMinor), null), `${shopOf(p)}, no currency yet`, 'rc-shop'))}
          </section>
        )}
        {answered.map((a) => (
          <p className="rc-answer" key={a.id}>
            <span>{a.name} counted in {a.currency}.</span>
            <button type="button" className="rc-link" aria-label={`Undo ${a.currency} for ${a.name}`} onClick={() => onUndoCurrency(a.id)}>Undo</button>
          </p>
        ))}
        {decided.map((d) => {
          const name = shopOf(byId.get(d.countId)!);
          return (
            <p className="rc-answer" key={d.countId}>
              <span>
                {d.decision === 'same' ? <><b className="rc-stamp">One payment</b> {name}, {d.ids.length} papers</> : `${name} kept as ${d.ids.length} payments`}
              </span>
              <button type="button" className="rc-link" aria-label={`Undo the answer about ${name}`} onClick={() => onUndoDouble(d)}>Undo</button>
            </p>
          );
        })}
        {undated.length > 0 && (
          <section aria-label="Undated">
            <hr />
            <h2 className="rc-row rc-dim"><span>Undated, not in any month</span></h2>
            {undated.map((p) => line(single(p), shopOf(p), money(BigInt(p.totalMinor), p.currency!), `${shopOf(p)}, undated`, 'rc-shop'))}
          </section>
        )}
        <hr />
        <footer className="rc-foot">
          {here.length > 0 && month === first && way === 'out' && <p className="rc-dim">Your first month. Each paper you file adds a line.</p>}
          {here.length > 0 && <p className="rc-dim">{here.length === 1 ? 'Made from 1 paper in your folder.' : `Made from ${here.length} papers in your folder.`}</p>}
          <p className="rc-row"><span>Ligpit</span><span>0.00</span></p>
          <button type="button" className="rc-link" onClick={onAbout}>About Ligpit and support</button>
        </footer>
      </article>
    </div>
  );
}

/** The date a line or a slip shows. */
export const dayOf = (p: MoneyPaper) => (p.date ? formatDate(p.date) : 'No date');
