// The Money page: what the filed papers say was paid, month by month.
import { useCallback, useEffect, useRef, useState } from 'react';
import type { MoneyPaper } from '../../lib/ipc';
import type { Slip as Message } from '../desk/deskStore';
import { PlaceHead } from '../shell/PlaceHead';
import { focusIsLost } from '../shell/focus';
import { Slip } from '../shell/Slip';
import { Behind } from './Behind';
import { useMoney } from './moneyStore';
import { Questions, questions } from './Questions';
import { Thread } from './Thread';
import { Receipt, type Answered } from './Receipt';
import { addMonths, blocks, counted, monthName, shopOf, type Line } from './totals';
import { Year } from './Year';
import './money.css';

interface Props {
  onLook: (id: number) => void;
  onBack: () => void;
  onAnnounce?: (text: string) => void;
  /** A layer is over the page, so its keys are not the page's. */
  covered?: boolean;
  /** Something changed the papers, so the amounts are read again. */
  revision?: number;
}

/** A line that stands for a single paper, or one of the receipt's lines, found again by key. */
function lineFor(data: ReturnType<typeof useMoney>['data'], month: string, way: 'out' | 'in', key: string): Line | null {
  if (!data) return null;
  if (key.startsWith('paper/')) {
    const p = counted(data).find((x) => `paper/${x.id}` === key);
    return p ? { key, label: shopOf(p), minor: BigInt(p.totalMinor), papers: [p] } : null;
  }
  for (const block of blocks(data, month, way)) {
    if (key === `${block.currency}/total`) return { key, label: 'Total', minor: block.total, papers: block.papers };
    for (const type of block.types) {
      if (type.key === key) return type;
      const shop = type.shops.find((s) => s.key === key);
      if (shop) return shop;
    }
  }
  return null;
}

export function MoneyPage({ onLook, onBack, onAnnounce, covered, revision }: Props) {
  const { data, problem, load, setCurrency, decide } = useMoney();
  const [picked, setPicked] = useState<string | null>(null);
  const [view, setView] = useState<'month' | 'year'>('month');
  const [way, setWay] = useState<'out' | 'in'>('out');
  const [hidden, setHidden] = useState(false);
  const [chosen, setChosen] = useState<string | null>(null);
  const [answered, setAnswered] = useState<Answered[]>([]);
  const page = useRef<HTMLDivElement>(null);
  const [said, setSaid] = useState<Message | null>(null);
  const [focusN, setFocusN] = useState(0);
  const focusWish = useRef<{ selectors?: string[]; question?: boolean } | null>(null);
  const answering = useRef(new Set<string>());
  /** How to take back each answer given here, the latest last. */
  const answers = useRef<{ about: string; back: () => void | Promise<unknown> }[]>([]);
  /** An answer taken back on the receipt is no longer there for the keyboard to take back. */
  const forget = (about: string) => (answers.current = answers.current.filter((a) => a.about !== about));
  const hush = useCallback(() => setSaid(null), []);
  const wishFocus = useCallback((want: { selectors?: string[]; question?: boolean }) => {
    focusWish.current = want;
    setFocusN((n) => n + 1);
  }, []);
  const focusSelectors = useCallback((selectors: string[]) => {
    for (const selector of selectors) {
      const found = page.current?.querySelectorAll<HTMLElement>(selector) ?? [];
      for (const el of found) {
        if (el.matches(':disabled') || el.closest('[inert]')) continue;
        el.focus();
        return true;
      }
    }
    return false;
  }, []);
  useEffect(() => {
    const want = focusWish.current;
    if (!want) return;
    focusWish.current = null;
    if (!focusIsLost(page.current)) return;
    if (want.question) {
      const card = page.current?.querySelector<HTMLElement>('.money-asks .ask');
      if (card) {
        card.focus();
        return;
      }
    }
    if (want.selectors && focusSelectors(want.selectors)) return;
    focusSelectors(['.rc-line', '.rc-answer .rc-link', '.money-asks .ask', '.year-strips button', '.money-problem button', '.rc-slip']);
    if (!page.current?.contains(document.activeElement)) page.current?.focus();
  }, [focusN, focusSelectors]);
  const told = (message: string, about?: string, back?: () => void | Promise<unknown>) => {
    if (about && back) answers.current.push({ about, back });
    setSaid((old) => ({ id: (old?.id ?? 0) + 1, message, ms: 8000, undo: !!back }));
    onAnnounce?.(message);
  };
  const undo = () => {
    const last = answers.current.pop();
    if (!last) return;
    const result = last.back();
    told('Taken back.');
    void Promise.resolve(result).then((saved) => {
      if (saved === false) setSaid(null);
      wishFocus({ selectors: ['.money-asks .ask', '.rc-answer .rc-link', '.rc-line'] });
    });
  };
  const afterAnswer = () => wishFocus({ question: true, selectors: ['.rc-answer .rc-link', '.rc-line'] });
  const afterPageChange = () => wishFocus({ selectors: ['.year-strips button', '.year table .quiet-link', '.rc-line', '.year .tb', '.money-asks .ask', '.money-problem button', '.rc-slip'] });
  const month = picked ?? data?.today.slice(0, 7) ?? null;
  const year = month?.slice(0, 4) ?? '';

  // Arriving puts the keyboard on the first line of the receipt, by the same rule as every place.
  const arrived = useRef(false);
  useEffect(() => {
    if (arrived.current) return;
    if (!data) return page.current?.focus();
    arrived.current = true;
    // Unless the person has already gone somewhere else while the figures were coming.
    const at = document.activeElement;
    // Without scrolling, so that the totals at the head of the receipt are what is seen first.
    if (at === page.current || at?.matches('body, .win')) (page.current?.querySelector<HTMLElement>('.rc-line') ?? page.current)?.focus({ preventScroll: true });
  }, [data]);
  useEffect(() => {
    if (revision !== undefined) void load();
  }, [revision, load]);

  const go = useCallback((to: string, keepFocus = false) => {
    setPicked(to);
    setChosen(null);
    onAnnounce?.(monthName(to));
    if (keepFocus) afterPageChange();
  }, [onAnnounce, afterPageChange]);
  const step = (by: number, keepFocus = false) => month && go(addMonths(month, view === 'year' ? by * 12 : by), keepFocus);
  const close = () => {
    const key = chosen;
    setChosen(null);
    [...(page.current?.querySelectorAll<HTMLElement>('[data-line]') ?? [])].find((el) => el.dataset.line === key)?.focus();
  };
  const flip = (next: 'out' | 'in', keepFocus = false) => {
    setWay(next);
    setChosen(null);
    if (keepFocus) afterPageChange();
  };

  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      if (covered || event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      const target = event.target as HTMLElement;
      // Layers over the page, and fields, keep their own keys.
      if (target.matches?.('input, textarea, [contenteditable]') || target.closest?.('[role="dialog"]')) return;
      const key = event.key.toLowerCase();
      if (key === 'arrowleft' || key === 'arrowright') {
        event.preventDefault();
        step(key === 'arrowleft' ? -1 : 1, true);
      } else if (key === 'arrowup' || key === 'arrowdown') {
        const lines = [...(page.current?.querySelectorAll<HTMLElement>('.rc-line') ?? [])];
        if (!lines.length) return;
        event.preventDefault();
        const at = lines.indexOf(document.activeElement as HTMLElement);
        lines[at < 0 ? 0 : Math.max(0, Math.min(lines.length - 1, at + (key === 'arrowup' ? -1 : 1)))]!.focus();
      } else if (key === 'y') {
        setView((v) => (v === 'year' ? 'month' : 'year'));
        setChosen(null);
        afterPageChange();
      } else if (key === 'i') flip(way === 'in' ? 'out' : 'in', true);
      else if (key === 'h') setHidden((h) => !h);
      else if (key === 'escape') {
        event.preventDefault();
        if (chosen) close();
        else onBack();
      }
    };
    window.addEventListener('keydown', keys);
    return () => window.removeEventListener('keydown', keys);
  });

  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      if (covered || !(event.metaKey || event.ctrlKey) || event.shiftKey || event.key.toLowerCase() !== 'z') return;
      if ((event.target as HTMLElement).matches?.('input, textarea, [contenteditable]')) return;
      // Here Undo means the last answer on this page, never a filing behind it.
      event.preventDefault();
      if (!event.repeat) undo();
    };
    window.addEventListener('keydown', keys, true);
    return () => window.removeEventListener('keydown', keys, true);
  });

  const line = chosen && month ? lineFor(data, month, way, chosen) : null;
  const asked = data && month ? questions(data, month, way) : null;
  const waiting = asked ? asked.currency.length + asked.doubles.length : 0;

  const answerCurrency = (paper: MoneyPaper, currency: string) => {
    const key = `currency:${paper.id}`;
    if (answering.current.has(key)) return;
    answering.current.add(key);
    const task = setCurrency(paper.id, currency);
    setAnswered((list) => [...list.filter((a) => a.id !== paper.id), { id: paper.id, name: shopOf(paper), currency }]);
    told(`${shopOf(paper)} now counts in ${currency}.`, `paper ${paper.id}`, () => {
      setAnswered((list) => list.filter((a) => a.id !== paper.id));
      return setCurrency(paper.id, null);
    });
    void task.then((saved) => {
      // Nothing was saved: it is not counted, and there is nothing to take back.
      if (!saved) {
        forget(`paper ${paper.id}`);
        setAnswered((list) => list.filter((a) => a.id !== paper.id));
        setSaid(null);
      }
      afterAnswer();
    }).finally(() => answering.current.delete(key));
  };
  const seg = <T extends string>(label: string, value: T, options: [T, string, string][], set: (v: T) => void) => (
    <div className="seg" role="group" aria-label={label}>
      {options.map(([v, text, key]) => (
        <button type="button" key={v} aria-pressed={value === v} aria-keyshortcuts={key || undefined} onClick={() => set(v)}>{text}</button>
      ))}
    </div>
  );

  return (
    <div className="money" ref={page} tabIndex={-1} aria-label="Money" role="region">
      <PlaceHead
        title="Money"
        onBack={onBack}
        actions={
          <button type="button" className="tb" aria-pressed={hidden} aria-keyshortcuts="h" onClick={() => setHidden(!hidden)}>
            Hide amounts <kbd>H</kbd>
          </button>
        }
      >
        <div className="money-when">
          <button type="button" className="tb" aria-label={view === 'year' ? 'Year before' : 'Month before'} onClick={() => step(-1)}>←</button>
          <span aria-live="polite">{month ? (view === 'year' ? year : monthName(month)) : ''}</span>
          <button type="button" className="tb" aria-label={view === 'year' ? 'Year after' : 'Month after'} onClick={() => step(1)}>→</button>
        </div>
        {seg('View', view, [['month', 'Month', ''], ['year', 'Year', 'y']], (v) => { setView(v); setChosen(null); })}
        {seg('Direction', way, [['out', 'Spending', ''], ['in', 'Money in', 'i']], flip)}
      </PlaceHead>
      {problem && (
        <p className="money-problem" role="alert">
          {problem} <button type="button" className="secondary" onClick={() => void load()}>Try again</button>
        </p>
      )}
      {data && month && (
        <div className="money-scroll">
          {view === 'year' ? (
            <Year data={data} year={year} way={way} hidden={hidden} onMonth={(to) => { setView('month'); go(to, true); }} />
          ) : (
            <div className={`money-desk${line ? ' looking' : ''}${waiting ? ' asking' : ''}`}>
              <div className="money-asks">
                <Questions data={data} month={month} way={way} hidden={hidden} onCurrency={answerCurrency} onLook={onLook}
                  onDouble={(d, decision) => {
                    const key = `double:${d.countId}`;
                    if (answering.current.has(key)) return;
                    answering.current.add(key);
                    const task = decide(d, decision);
                    told(decision === 'same' ? 'Counted once.' : 'Kept as separate payments.', `papers ${d.ids.join()}`, () => decide(d, null));
                    void task.then((saved) => {
                      if (!saved) {
                        forget(`papers ${d.ids.join()}`);
                        setSaid(null);
                      }
                      afterAnswer();
                    }).finally(() => answering.current.delete(key));
                  }} />
              </div>
              <div className="money-receipt" key={month + way}>
                <Receipt data={data} month={month} way={way} hidden={hidden} chosen={chosen} answered={answered.filter((a) => data.papers.some((p) => p.id === a.id && p.date?.startsWith(month) && p.moneyDirection === way))}
                  waiting={waiting}
                  onLine={(l) => (chosen === l.key ? close() : setChosen(l.key))}
                  onQuestions={() => {
                    // In a narrow window an open paper covers the questions, so it is put away first.
                    setChosen(null);
                    setTimeout(() => page.current?.querySelector<HTMLElement>('.ask button.secondary, .ask button.ask-code')?.focus());
                  }}
                  onUndoCurrency={(id) => {
                    forget(`paper ${id}`);
                    setAnswered((list) => list.filter((a) => a.id !== id));
                    void setCurrency(id, null).then(afterAnswer);
                  }}
                  onUndoDouble={(d) => {
                    forget(`papers ${d.ids.join()}`);
                    void decide(d, null).then(afterAnswer);
                  }}
                  onAbout={() => document.querySelector<HTMLElement>('.about-name')?.click()} />
              </div>
              <div className="money-paper">
                {line && <Behind line={line} hidden={hidden} onLook={onLook} onClose={close} />}
              </div>
              {line?.papers.length === 1 && <Thread of={line.key} />}
            </div>
          )}
          <p className="money-keys">
            <kbd>←</kbd> <kbd>→</kbd> month · <kbd>↑</kbd> <kbd>↓</kbd> lines · <kbd>Y</kbd> year · <kbd>I</kbd> money in · <kbd>H</kbd> hide amounts
          </p>
        </div>
      )}
      <div className="money-lip" aria-hidden="true" />
      <Slip slip={said} onDone={hush} onUndo={undo} />
    </div>
  );
}
