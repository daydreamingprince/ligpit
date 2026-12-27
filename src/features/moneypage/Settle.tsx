// One uncounted paper at a time: look at it, say what it shows, go to the next. Nothing is filled in by guessing.
import { useEffect, useRef, useState, type FormEvent } from 'react';
import type { MoneySetChanges } from '../../lib/ipc';
import { COMMON, currencyName, formatNumber, parseTyped, placesOf, toDecimal, toMinor } from '../money/money';
import type { BookPaper } from './core';
import { oddPlaces, placesIn, shopOf, why } from './ledger';
import { amountOf, dayOf, Picture } from './Paper';
import { WHY } from './sheet';

const ASK = {
  noDirection: 'Ligpit can’t tell if this money was paid or received. Which is it?',
  noAmount: 'Ligpit found no amount. Type the total you see on it.',
  noCurrency: 'It names no currency. Which one is it?',
  unsure: 'The amount was hard to read. Check it against the paper.',
  noDate: 'It has no date, so it is in no month. Open its drawer to give it a date.',
};

interface Props {
  paper: BookPaper;
  /** This paper is number `at` of `of` in this round. */
  at: number;
  of: number;
  /** The currencies already in the folder, offered first. */
  used: string[];
  covered: boolean;
  onAnswer: (changes: MoneySetChanges) => Promise<boolean>;
  onSkip: () => void;
  onLook: (id: number) => void;
  onClose: () => void;
}

export function Settle({ paper, at, of, used, covered, onAnswer, onSkip, onLook, onClose }: Props) {
  const reason = why(paper)!;
  const read = () => {
    if (paper.totalMinor === null) return '';
    return oddPlaces(paper) ? toDecimal(BigInt(paper.totalMinor), placesIn(paper)) : formatNumber(BigInt(paper.totalMinor), paper.currency);
  };
  const [amount, setAmount] = useState(read);
  const [code, setCode] = useState(paper.currency ?? '');
  const [wrong, setWrong] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const form = useRef<HTMLFormElement>(null);
  const codes = [...new Set([...used, ...COMMON])].slice(0, 5);
  const fixed = reason === 'noDate';
  const wayOnly = reason === 'noDirection';

  useEffect(() => {
    // The first thing still missing gets the keyboard.
    const want = reason === 'noCurrency' ? '.mp-code' : reason === 'noDate' ? '.mp-open' : reason === 'noDirection' ? '.mp-way' : 'input[name="amount"]';
    form.current?.querySelector<HTMLElement>(want)?.focus({ preventScroll: true });
  }, [reason, covered]);

  const save = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || wayOnly) return;
    const currency = code.trim().toUpperCase();
    if (!currency) return setWrong('Choose the currency.');
    const places = placesOf(currency);
    // A number read before the currency was known has two decimals; yen has none, so zeros may go.
    const typed = places === 0 ? amount.trim().replace(/\.0+$/, '') : amount;
    const found = parseTyped(typed, currency);
    if (!found || (found.currency && found.currency !== currency)) {
      return setWrong(amount.trim() ? `That is not an amount in ${currency}${places === 0 ? ', which has no cents' : ''}.` : 'Type the amount.');
    }
    setBusy(true);
    const saved = await onAnswer({ totalMinor: toMinor(found.decimal, places).minor.toString(), currency });
    if (!saved) {
      setBusy(false);
      setWrong('That could not be saved. Try again.');
    }
  };

  return (
    <section className="ask mp-settle" aria-label={`Settle ${shopOf(paper)}`}>
      <div className="behind-head">
        <h2 className="side-title">{at} of {of} · {WHY[reason]}</h2>
        <button type="button" className="tb" onClick={onClose}>Stop <kbd>Esc</kbd></button>
      </div>
      <button type="button" className="mp-peek" onClick={() => onLook(paper.id)} aria-label={`Look closer at ${shopOf(paper)}`}>
        <Picture id={paper.id} covered={covered} width={180} height={190} />
      </button>
      <h3>{shopOf(paper)}</h3>
      <p>{dayOf(paper)} · {paper.drawer ?? 'No drawer'}{paper.totalMinor !== null && ` · reads ${amountOf(paper, covered)}`}</p>
      <p className="mp-ask">{ASK[reason]}</p>
      <form ref={form} onSubmit={(e) => void save(e)} noValidate>
        {!fixed && !wayOnly && !covered && (
          <>
            <label className="mp-amount">
              Amount
              <input name="amount" inputMode="decimal" autoComplete="off" spellCheck={false} value={amount} aria-invalid={!!wrong}
                onChange={(e) => { setAmount(e.target.value); setWrong(null); }} />
            </label>
            <div className="ask-row" role="group" aria-label="Currency">
              {codes.map((c) => (
                <button type="button" className="ask-code mp-code" key={c} aria-pressed={code === c} title={currencyName(c)} aria-label={currencyName(c)}
                  onClick={() => { setCode(c); setWrong(null); }}>
                  {c}
                </button>
              ))}
              <input className="mp-other" aria-label="Other currency, three letters" placeholder="Other" maxLength={3} spellCheck={false}
                value={codes.includes(code) ? '' : code} onChange={(e) => { setCode(e.target.value.toUpperCase()); setWrong(null); }} />
            </div>
          </>
        )}
        {!fixed && !wayOnly && covered && <p className="mp-ask">Amounts are covered. Press H to answer.</p>}
        {wrong && <p className="mp-wrong" role="alert">{wrong}</p>}
        <div className="ask-row">
          {wayOnly ? (
            <>
              <button type="button" className="secondary mp-way" onClick={() => void onAnswer({ moneyDirection: 'out' })}>I paid this</button>
              <button type="button" className="secondary" onClick={() => void onAnswer({ moneyDirection: 'in' })}>I was paid</button>
            </>
          ) : fixed ? (
            <button type="button" className="secondary mp-open" onClick={() => onLook(paper.id)}>Open the paper</button>
          ) : (
            <button type="submit" className="secondary mp-save" disabled={busy || covered}>{reason === 'unsure' ? 'That’s right' : 'Save'}</button>
          )}
          <button type="button" className="secondary" onClick={onSkip}>Skip</button>
          {!fixed && (
            <button type="button" className="rc-link" onClick={() => void onAnswer({ moneyDirection: 'notPayment' })}>Not a payment</button>
          )}
        </div>
      </form>
    </section>
  );
}
