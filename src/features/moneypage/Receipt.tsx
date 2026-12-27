// The rows, printed. Each line that stands for a paper is a button that brings it out.
import { memo } from 'react';
import type { SheetRow } from './sheet';

const MARK = 'M17 12L22 18L27 12L32 18L37 12L42 18L47 12L47 52.5L17 82.5ZM21.5 87L51.5 57L76 57L76 87ZM79 53.5a4.5 4.5 0 0 1 9 0v37a4.5 4.5 0 0 1-9 0ZM53 12h32a3 3 0 0 1 3 3v24a3 3 0 0 1-3 3H53a3 3 0 0 1-3-3V15a3 3 0 0 1 3-3ZM57 20v5h24v-5ZM57 30v5h17v-5Z';

/** A receipt this long is printed flat: a shadow filter over thousands of lines stalls the window. */
const LONG = 150;

interface Props {
  label: string;
  rows: SheetRow[];
  /** The chosen line: `paper:12` or `group:PHP/Bills`. */
  chosen: string | null;
  onPick: (key: string) => void;
  onMonth: (month: string) => void;
}

function Row({ row, chosen, onPick, onMonth }: { row: SheetRow } & Omit<Props, 'label' | 'rows'>) {
  switch (row.kind) {
    case 'head':
      return <p className={`mp-center${row.dim ? ' rc-dim' : ''}`}>{row.text}</p>;
    case 'rule':
      return <hr />;
    case 'title':
      return (
        <h2 className="rc-row rc-dim mp-title">
          <span>{row.left}</span>
          <span>{row.right}</span>
        </h2>
      );
    case 'note':
      return <p className="mp-note">{row.text}</p>;
    case 'total':
      return (
        <p className={`rc-row mp-total${row.label === 'Ligpit' ? ' mp-sign' : ''}`}>
          <span>{row.label}</span>
          <span>{row.amount}</span>
        </p>
      );
    case 'paper': {
      const key = `paper:${row.paper}`;
      return (
        <button type="button" className="rc-line mp-line" data-line={key} aria-pressed={chosen === key} aria-label={`${row.spoken}. Show the paper`} onClick={() => onPick(key)}>
          <span className="mp-day">{row.day}</span>
          <span className="mp-shop">
            {row.shop}
            <small>{row.under}</small>
          </span>
          <span className="rc-amount">{row.amount}{row.doubtful && <span aria-hidden="true"> *</span>}</span>
        </button>
      );
    }
    case 'group': {
      const key = `group:${row.key}`;
      return (
        <button type="button" className="rc-line mp-line" data-line={key} aria-pressed={chosen === key} aria-label={`${row.spoken}. Show the papers`} onClick={() => onPick(key)}>
          <span className="mp-shop">
            {row.label}
            <small>{row.under}</small>
          </span>
          <span className="rc-amount">{row.amount}</span>
        </button>
      );
    }
    case 'month':
      return (
        <button type="button" className="rc-line mp-line mp-month" data-line={row.month} aria-label={`${row.spoken}. Show the month`} onClick={() => onMonth(row.month)}>
          <span className="mp-shop">
            {row.label}
            {row.under && <small>{row.under}</small>}
          </span>
          <span className="rc-amount">
            {row.amounts.map((a, i) => (
              <span key={i}>{a}</span>
            ))}
          </span>
        </button>
      );
  }
}

export const Receipt = memo(function Receipt({ label, rows, ...rest }: Props) {
  return (
    <div className={`rc-lift mp-lift${rows.length > LONG ? ' mp-long' : ''}`}>
      <article className="rc mp-rc" role="article" aria-label={label}>
        <header className="rc-head">
          <svg viewBox="13 8 81 91" width="22" height="25" aria-hidden="true"><path fill="currentColor" fillRule="evenodd" d={MARK} /></svg>
          <p className="rc-brand">Ligpit</p>
        </header>
        {rows.map((row, i) => (
          <Row key={row.kind === 'paper' ? `p${row.paper}` : i} row={row} {...rest} />
        ))}
      </article>
    </div>
  );
});
