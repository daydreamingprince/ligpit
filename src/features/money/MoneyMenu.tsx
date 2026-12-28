// Choosing the currency, and whether money went out or came in, from the filing sentence.
import { useEffect, useLayoutEffect, useRef, useState, type FormEvent, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import type { MoneyDirection } from '../../lib/ipc';
import type { Edits, PaperMoney } from '../desk/paperModel';
import { COMMON, currencyName, isCurrency } from './money';
import './money.css';

/** Three letters for a currency that is not in the list. */
export function OtherCurrency({ onPick }: { onPick: (code: string) => void }) {
  const [code, setCode] = useState('');
  const [wrong, setWrong] = useState(false);
  const submit = (event: FormEvent) => {
    event.preventDefault();
    const upper = code.trim().toUpperCase();
    if (isCurrency(upper)) onPick(upper);
    else setWrong(true);
  };
  return (
    <form className="cur-other" onSubmit={submit}>
      <label>
        Other
        <input value={code} maxLength={3} spellCheck={false} placeholder="CHF" aria-label="Other currency, three letters"
          aria-invalid={wrong} onChange={(e) => { setCode(e.target.value); setWrong(false); }} />
      </label>
      <button type="submit" className="cur-use">Use</button>
      {wrong && <span role="alert">No currency has those letters.</span>}
    </form>
  );
}

const DIRECTIONS: [MoneyDirection, string][] = [['out', 'Money out'], ['in', 'Money in'], ['notPayment', 'Not a payment']];

interface Props {
  money: PaperMoney;
  onEdit: (patch: Edits) => void;
  /** In the sentence itself, asking for the currency. */
  inline?: boolean;
  /** Tells a paper's owner which control opened the menu, so focus can follow the choice. */
  onStart?: (where: 'inline' | 'below') => void;
}

export function MoneyButton({ money, onEdit, inline, onStart }: Props) {
  const [at, setAt] = useState<DOMRect | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const word = DIRECTIONS.find(([value]) => value === money.direction)![1];
  const close = (focus = true) => {
    const own = button.current;
    const scope = own?.closest('.filed, .say');
    const before = document.activeElement;
    setAt(null);
    // Once the currency is chosen the question is gone, and the keyboard goes back to the
    // control that replaced it, or to the same control when it is still there. If the person
    // moves it somewhere else first, the control stays where they put it.
    if (focus) {
      let moved = false;
      const note = (event: FocusEvent) => {
        const target = event.target;
        if (target instanceof Element && target !== document.body && target !== before && target !== own) moved = true;
      };
      document.addEventListener('focusin', note, true);
      setTimeout(() => {
        document.removeEventListener('focusin', note, true);
        if (moved) return;
        if (own?.isConnected) {
          own.focus();
          return;
        }
        const next = scope?.querySelector<HTMLElement>('.cur-ask, .cur-line .quiet-link')
          ?? document.querySelector<HTMLElement>('.win');
        next?.focus();
      });
    }
  };
  return (
    <>
      <button
        ref={button}
        type="button"
        className={inline ? 'cur-ask' : 'quiet-link'}
        aria-haspopup="dialog"
        aria-expanded={!!at}
        aria-label={inline ? 'Which currency? Choose' : `${money.currency ? `${money.currency}, ${word.toLowerCase()}` : word}. Change`}
        onClick={() => {
          if (at) close();
          else {
            onStart?.(inline ? 'inline' : 'below');
            setAt(button.current!.getBoundingClientRect());
          }
        }}
      >
        {inline ? 'which currency?' : money.currency ? `${money.currency} · ${word}` : word}
      </button>
      {at && createPortal(<Menu money={money} at={at} onEdit={onEdit} onClose={close} />, document.body)}
    </>
  );
}

/** Under the sentence, for a paper whose currency is already known. */
export function AmountControls({ money, onEdit, onStart }: Omit<Props, 'inline'>) {
  return (
    <p className="cur-line">
      <MoneyButton money={money} onEdit={onEdit} onStart={onStart} />
    </p>
  );
}

function Menu({ money, at, onEdit, onClose }: Omit<Props, 'inline'> & { at: DOMRect; onClose: (focus?: boolean) => void }) {
  const menu = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const el = menu.current!;
    const below = at.bottom + 6;
    el.style.top = `${below + el.offsetHeight > window.innerHeight - 8 ? Math.max(8, at.top - el.offsetHeight - 6) : below}px`;
    el.style.left = `${Math.max(8, Math.min(at.left, window.innerWidth - el.offsetWidth - 8))}px`;
    // The keyboard starts on the currency in question: the guessed one, the known one, or the first.
    const first = money.guess ?? money.currency;
    const codes = first && !COMMON.includes(first) ? [first, ...COMMON] : [...COMMON].sort((a, b) => Number(b === first) - Number(a === first));
    const wanted = first ?? codes[0];
    (el.querySelector<HTMLElement>(`.cur-grid button[data-code="${wanted}"]`) ?? el.querySelector<HTMLElement>('.cur-grid button'))?.focus();
  }, [at]);
  useEffect(() => {
    const outside = (event: Event) => {
      if (!menu.current?.contains(event.target as Node)) onClose(false);
    };
    document.addEventListener('mousedown', outside);
    return () => document.removeEventListener('mousedown', outside);
  }, [onClose]);

  // A paper's likely currency comes first. It is offered, never chosen for the person.
  const first = money.guess ?? money.currency;
  const codes = first && !COMMON.includes(first) ? [first, ...COMMON] : [...COMMON].sort((a, b) => Number(b === first) - Number(a === first));

  // Nothing typed here reaches the desk's own keys.
  const keys = (event: KeyboardEvent) => {
    event.stopPropagation();
    const items = [...menu.current!.querySelectorAll<HTMLElement>('button, input')];
    const at = items.indexOf(event.target as HTMLElement);
    const by = event.key === 'ArrowDown' ? 1 : event.key === 'ArrowUp' ? -1 : event.key === 'Tab' ? (event.shiftKey ? -1 : 1) : 0;
    if (event.key === 'Escape') {
      event.preventDefault();
      onClose();
    } else if (by) {
      event.preventDefault();
      items[(at + by + items.length) % items.length]!.focus();
    }
  };

  return (
    <div ref={menu} className="pop cur-menu" role="dialog" aria-modal="true" aria-label="Currency and direction" onKeyDown={keys} onMouseDown={(e) => e.stopPropagation()}>
      <div role="group" aria-label="Currency" className="cur-grid">
        {codes.map((code) => (
          <button key={code} type="button" data-code={code} aria-pressed={money.currency === code} onClick={() => { onEdit({ currency: code, badAmount: undefined }); onClose(); }}>
            <b>{code}</b> {currencyName(code)}
          </button>
        ))}
      </div>
      <OtherCurrency onPick={(code) => { onEdit({ currency: code, badAmount: undefined }); onClose(); }} />
      <div role="group" aria-label="Which way the money went" className="cur-way">
        {DIRECTIONS.map(([value, label]) => (
          <button key={value} type="button" aria-pressed={money.direction === value} onClick={() => { onEdit({ direction: value }); onClose(); }}>
            {label}
          </button>
        ))}
      </div>
    </div>
  );
}
