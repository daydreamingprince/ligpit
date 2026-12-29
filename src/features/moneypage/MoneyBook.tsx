// The Money page: a month printed as one long receipt, what is left out of it beside it, and no charts.
import { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from 'react';
import type { MoneySetChanges, PossibleDouble } from '../../lib/ipc';
import type { Slip as Message } from '../desk/deskStore';
import { focusIsLost } from '../shell/focus';
import { PlaceHead } from '../shell/PlaceHead';
import { shortcut } from '../shell/platform';
import { Slip } from '../shell/Slip';
import { tauriCore, type Book, type BookPaper, type MoneyCore } from './core';
import { directionSavedMessage } from '../money/money';
import { addMonths, csvRows, monthBook, monthName, monthsUsed, shopOf, unreadPapers, why, type Way } from './ledger';
import { amountOf, dayOf, Opened } from './Paper';
import { Receipt } from './Receipt';
import { Settle } from './Settle';
import { monthSheet, notCounted, plural, UNREAD, unreadTitle, WHY, yearSheet, type Layout } from './sheet';
import '../money/money.css';
import './moneypage.css';

interface Props {
  onLook: (id: number) => void;
  onBack: () => void;
  onAnnounce?: (text: string) => void;
  /** A layer is over the page, so its keys are not the page's. */
  covered?: boolean;
  /** Something changed the papers, so the amounts are read again. */
  revision?: number;
  core?: MoneyCore;
}

const PROBLEM = 'Ligpit couldn’t read the amounts from your folder. Your files are safe.';

export function MoneyBook({ onLook, onBack, onAnnounce, covered: under, revision, core = tauriCore }: Props) {
  const [book, setBook] = useState<Book | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const [view, setView] = useState<'month' | 'year'>('month');
  const [way, setWay] = useState<Way>('out');
  const [layout, setLayout] = useState<Layout>('list');
  const [hidden, setHidden] = useState(false);
  const [chosen, setChosen] = useState<string | null>(null);
  /** Papers to settle, taken when the round starts, so an answer does not shuffle the rest. */
  const [round, setRound] = useState<{ ids: number[]; at: number } | null>(null);
  const [said, setSaid] = useState<Message | null>(null);
  const page = useRef<HTMLDivElement>(null);
  const undos = useRef<(() => Promise<unknown>)[]>([]);
  const busy = useRef(false);
  const arrived = useRef(false);
  const focusWish = useRef<{ key: string | null } | null>(null);
  const [, setFocusN] = useState(0);

  const load = useCallback(
    () =>
      core.book().then(
        (found) => {
          setBook(found);
          setProblem(null);
          return found;
        },
        () => {
          setProblem(PROBLEM);
          return null;
        },
      ),
    [core],
  );
  useEffect(() => void load(), [load, revision]);

  const month = picked ?? book?.today.slice(0, 7) ?? null;
  const year = month?.slice(0, 4) ?? '';
  // A long month prints after the keys that asked for it have answered.
  const shown = useDeferredValue(month);
  const of = useMemo(() => (book && month ? monthBook(book, month, way) : null), [book, month, way]);
  const rows = useMemo(
    () => (!book || !shown ? [] : view === 'year' ? yearSheet(book, shown.slice(0, 4), way, hidden) : monthSheet(book, shown, way, layout, hidden)),
    [book, shown, view, way, layout, hidden],
  );
  const byId = useMemo(() => new Map(book?.papers.map((p) => [p.id, p])), [book]);
  const waiting = view === 'month' ? (of?.waiting ?? []) : [];
  const settling = round ? byId.get(round.ids[round.at]!) : undefined;
  const used = [...new Set(book?.papers.flatMap((p) => (p.currency ? [p.currency] : [])) ?? [])];

  const open = useMemo((): { label: string; papers: BookPaper[] } | null => {
    if (!chosen || !of) return null;
    if (chosen.startsWith('paper:')) {
      const p = byId.get(Number(chosen.slice(6)));
      // With one payment decided, the other papers of it come out too.
      return p ? { label: shopOf(p), papers: [p, ...(of.folded.get(p.id) ?? [])] } : null;
    }
    const row = rows.find((r) => r.kind === 'group' && `group:${r.key}` === chosen);
    return row?.kind === 'group' ? { label: row.label, papers: row.papers.map((id) => byId.get(id)!) } : null;
  }, [chosen, of, rows, byId]);

  const tell = useCallback((message: string, undo: boolean) => {
    setSaid((old) => ({ id: (old?.id ?? 0) + 1, message, ms: 8000, undo }));
    onAnnounce?.(message);
  }, [onAnnounce]);
  const hush = useCallback(() => setSaid(null), []);

  const turn = () => {
    setChosen(null);
    setRound(null);
  };
  const focusFirst = (key: string | null) => {
    const root = page.current;
    if (!root) return;
    const lines = [...root.querySelectorAll<HTMLElement>('.mp-line')];
    const wanted = key ? lines.find((el) => el.dataset.line === key) : null;
    const targets = [
      wanted,
      ...lines,
      ...root.querySelectorAll<HTMLElement>('.mp-jump'),
      ...root.querySelectorAll<HTMLElement>('.mp-side button'),
      ...root.querySelectorAll<HTMLElement>('.mp-tools button'),
      ...root.querySelectorAll<HTMLElement>('.money-when button'),
      ...root.querySelectorAll<HTMLElement>('.placehead button'),
    ];
    const target = targets.find((el) => el && !el.matches(':disabled') && !el.closest('[inert]')) ?? root;
    target.focus({ preventScroll: false });
  };
  const wishFocus = useCallback((key: string | null = null) => {
    focusWish.current = { key };
    setFocusN((n) => n + 1);
  }, []);
  // The receipt's rows arrive one deferred render after the month changes.
  const rowsReady = !!book && (!month || shown === month);
  useEffect(() => {
    const want = focusWish.current;
    if (!want || !rowsReady) return;
    focusWish.current = null;
    if (!focusIsLost(page.current)) return;
    focusFirst(want.key);
  });
  // Arriving puts the keyboard on the first line of the receipt, by the rule every place follows.
  useEffect(() => {
    if (arrived.current) return;
    if (!book) {
      page.current?.focus({ preventScroll: true });
      return;
    }
    if (!rowsReady) return;
    arrived.current = true;
    const at = document.activeElement;
    if (at === page.current || at?.matches('body, .win')) {
      (page.current?.querySelector<HTMLElement>('.mp-line') ?? page.current)?.focus({ preventScroll: true });
    }
  }, [book, rowsReady]);

  const go = (to: string) => {
    setPicked(to);
    turn();
    onAnnounce?.(monthName(to));
    wishFocus();
  };
  const step = (by: number) => month && go(addMonths(month, view === 'year' ? by * 12 : by));
  const look = (next: 'month' | 'year') => {
    setView(next);
    turn();
    wishFocus();
  };
  const flip = (next: Way) => {
    setWay(next);
    turn();
    wishFocus();
  };
  const cover = () => {
    setHidden((h) => !h);
    onAnnounce?.(hidden ? 'Amounts shown.' : 'Amounts covered.');
  };

  const close = () => {
    const key = chosen;
    setChosen(null);
    setRound(null);
    wishFocus(key);
  };
  const settle = (ids = waiting.map((p) => p.id)) => {
    if (!ids.length) return;
    setChosen(null);
    setRound({ ids, at: 0 });
  };
  const next = () => {
    if (!round) return;
    if (round.at + 1 < round.ids.length) return setRound({ ...round, at: round.at + 1 });
    setRound(null);
    wishFocus();
  };

  const answer = async (changes: MoneySetChanges) => {
    if (!settling || busy.current) return false;
    busy.current = true;
    try {
      const saved = await core.set(settling.id, changes);
      undos.current.push(() => core.undo(settling.id));
      const after = (await load())?.papers.find((p) => p.id === settling.id);
      const directionSaved = saved && typeof saved === 'object'
        ? (saved as { directionSaved?: { direction: 'in' | 'out'; name: string } }).directionSaved
        : undefined;
      const said = changes.moneyDirection === 'notPayment' ? 'is left out as not a payment.' : after && why(after) ? 'is saved. It is not counted yet.' : 'is counted.';
      tell(directionSaved ? directionSavedMessage(directionSaved) : `${shopOf(settling)} ${said}`, true);
      next();
      return true;
    } catch {
      return false;
    } finally {
      busy.current = false;
    }
  };
  const decide = async (double: PossibleDouble, decision: 'same' | 'different') => {
    try {
      await core.decide(double.ids, decision);
      undos.current.push(() => core.decide(double.ids, null));
      await load();
      tell(decision === 'same' ? 'Counted once.' : 'Kept as separate payments.', true);
      wishFocus();
    } catch {
      tell('That answer couldn’t be saved. Try again.', false);
    }
  };
  const undo = async () => {
    const back = undos.current.pop();
    if (!back) return;
    try {
      await back();
      await load();
      tell('Taken back.', false);
      wishFocus();
    } catch {
      tell('That could not be taken back.', false);
    }
  };

  const fileName = `Ligpit ${way === 'in' ? 'money in' : 'spending'} ${view === 'year' ? year : month}`;
  const save = async (work: () => Promise<string | null>, failed: string) => {
    if (hidden) return tell('Uncover the amounts first. A saved copy shows them.', false);
    try {
      const path = await work();
      if (path) tell(`Saved ${path.split(/[\\/]/).pop()}.`, false);
    } catch {
      tell(failed, false);
    }
  };
  const print = () => {
    if (!core.print) return;
    if (hidden) return tell('Uncover the amounts first. A printed copy shows them.', false);
    void core.print().catch(() => tell('The receipt couldn’t be printed. Try again.', false));
  };
  const saveCsv = () => {
    if (!book || !month) return;
    const months = view === 'year' ? Array.from({ length: 12 }, (_, i) => `${year}-${String(i + 1).padStart(2, '0')}`) : [month];
    const parts = months.map((m) => monthBook(book, m, way));
    // Undated papers wait in every month; in a year's file they are listed once.
    const waitingOnce = [...new Map(parts.flatMap((p) => p.waiting).map((p) => [p.id, p])).values()];
    const all = { ...parts[0]!, lines: parts.flatMap((p) => p.lines), waiting: waitingOnce, doubles: parts.flatMap((p) => p.doubles) };
    void save(() => core.saveCsv(`${fileName}.csv`, csvRows(all, unreadPapers(book))), 'The CSV couldn’t be saved. Try again.');
  };
  const savePdf = () => void save(() => core.savePdf!(`${fileName}.pdf`, rows), 'The PDF couldn’t be saved. Try again.');

  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      if (under || event.defaultPrevented || event.altKey) return;
      const target = event.target as HTMLElement;
      const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
      const command = event.metaKey || event.ctrlKey;
      if (target.closest?.('[role="dialog"]')) return;
      const typing = target.matches?.('input, textarea, [contenteditable]');
      if (command) {
        if (event.shiftKey || typing) return;
        if (command && key === 'z') {
          event.preventDefault();
          if (!event.repeat) void undo();
        } else if (command && key === 'p' && core.print) {
          event.preventDefault();
          print();
        }
        return;
      }
      if (key === 'Escape') {
        event.preventDefault();
        if (chosen || round) close();
        else onBack();
        return;
      }
      if (typing) return;
      // While a paper is being settled, the other keys must not turn the page under it.
      if (target.closest?.('.mp-settle') && key !== 'h') return;
      if (key === 'ArrowLeft' || key === 'ArrowRight') {
        event.preventDefault();
        step(key === 'ArrowLeft' ? -1 : 1);
      } else if (key === 'ArrowUp' || key === 'ArrowDown') {
        const lines = [...(page.current?.querySelectorAll<HTMLElement>('.mp-line') ?? [])];
        if (!lines.length) return;
        event.preventDefault();
        const at = lines.indexOf(document.activeElement as HTMLElement);
        lines[at < 0 ? 0 : Math.max(0, Math.min(lines.length - 1, at + (key === 'ArrowUp' ? -1 : 1)))]!.focus();
      } else if (key === 'y') look(view === 'year' ? 'month' : 'year');
      else if (key === 'i') flip(way === 'in' ? 'out' : 'in');
      else if (key === 'h') cover();
      else if (key === 's' && !round) {
        event.preventDefault();
        settle();
      }
    };
    // Command keys are taken on the way down, before the app's own Undo marks them as handled.
    const early = (event: KeyboardEvent) => {
      if (event.metaKey || event.ctrlKey) keys(event);
    };
    window.addEventListener('keydown', early, true);
    window.addEventListener('keydown', keys);
    return () => {
      window.removeEventListener('keydown', early, true);
      window.removeEventListener('keydown', keys);
    };
  });

  const nearest = (() => {
    if (!book || !month || view !== 'month' || !of || of.lines.length || of.waiting.length) return null;
    const all = monthsUsed(book, way);
    return [...all].reverse().find((m) => m < month) ?? all.find((m) => m > month) ?? null;
  })();
  const seg = <T extends string>(label: string, value: T, options: [T, string, string][], set: (v: T) => void) => (
    <div className="seg" role="group" aria-label={label}>
      {options.map(([v, text, key]) => (
        <button type="button" key={v} aria-pressed={value === v} aria-keyshortcuts={key || undefined} onClick={() => set(v)}>{text}</button>
      ))}
    </div>
  );
  const doubles = view === 'month' ? (of?.doubles ?? []) : [];
  const unread = book ? unreadPapers(book) : [];
  const lostAnswers = !!book?.problems.some((p) => p.id === null);
  const quiet = !open && !settling && !waiting.length && !doubles.length && !unread.length && !lostAnswers;

  return (
    <div className="money mp" ref={page} tabIndex={-1} role="region" aria-label="Money">
      <PlaceHead
        title="Money"
        onBack={onBack}
        actions={
          <button type="button" className="tb" aria-pressed={hidden} aria-keyshortcuts="h" onClick={cover}>
            Cover amounts <kbd>H</kbd>
          </button>
        }
      >
        <div className="money-when">
          <button type="button" className="tb" aria-label={view === 'year' ? 'Year before' : 'Month before'} onClick={() => step(-1)}>←</button>
          <span aria-live="polite">{month ? (view === 'year' ? year : monthName(month)) : ''}</span>
          <button type="button" className="tb" aria-label={view === 'year' ? 'Year after' : 'Month after'} onClick={() => step(1)}>→</button>
        </div>
        {seg('View', view, [['month', 'Month', ''], ['year', 'Year', 'y']], look)}
        {seg('Direction', way, [['out', 'Spending', ''], ['in', 'Money in', 'i']], flip)}
      </PlaceHead>
      {problem && (
        <p className="money-problem" role="alert">
          {problem} <button type="button" className="secondary" onClick={() => void load()}>Try again</button>
        </p>
      )}
      {book && month && (
        <div className={`mp-desk${quiet ? ' mp-alone' : ''}${open || settling ? ' mp-looking' : ''}`}>
          <div className="mp-printer">
            <div className="mp-slot" aria-hidden="true"><i /></div>
            <div className="mp-feed">
              <Receipt key={`${view}${view === 'year' ? shown?.slice(0, 4) : shown}${way}${layout}`}
                label={`${way === 'in' ? 'Money in' : 'Spending'}, ${view === 'year' ? year : monthName(month)}`}
                rows={rows} chosen={chosen}
                onPick={(key) => { setRound(null); setChosen((old) => (old === key ? null : key)); }}
                onMonth={(m) => { setView('month'); go(m); }} />
              {nearest && (
                <button type="button" className="secondary mp-jump" onClick={() => go(nearest)}>Go to {monthName(nearest)}</button>
              )}
            </div>
          </div>
          <aside className="mp-side" aria-label="What is not on the receipt">
            {settling && round ? (
              <Settle key={settling.id} paper={settling} at={round.at + 1} of={round.ids.length} used={used} covered={hidden}
                onAnswer={answer} onSkip={next} onLook={onLook} onClose={close} />
            ) : open ? (
              <Opened label={open.label} papers={open.papers} covered={hidden} onLook={onLook} onClose={close} />
            ) : (
              <>
                {unread.length > 0 && (
                  <section className="ask mp-waiting" aria-label={unreadTitle(unread.length)}>
                    <h3>{unreadTitle(unread.length)}</h3>
                    <p>The totals may not be complete.</p>
                    <ul>
                      {unread.map((p) => (
                        <li key={p.id}>
                          <button type="button" onClick={() => onLook(p.id!)}>
                            <span>{p.name}<small>{UNREAD[p.reason]}</small></span>
                          </button>
                        </li>
                      ))}
                    </ul>
                  </section>
                )}
                {lostAnswers && <p className="mp-quiet">A saved answer about two payments couldn’t be read. Ligpit may ask you again.</p>}
                {waiting.length > 0 && (
                  <section className="ask mp-waiting" aria-label={notCounted(waiting.length)}>
                    <h3>{notCounted(waiting.length)}</h3>
                    <ul>
                      {waiting.slice(0, 4).map((p) => (
                        <li key={p.id}>
                          <button type="button" onClick={() => settle([p.id, ...waiting.filter((o) => o !== p).map((o) => o.id)])}>
                            <span>{shopOf(p)}<small>{WHY[why(p)!]} · {dayOf(p)}</small></span>
                            <span>{p.totalMinor === null ? '?' : amountOf(p, hidden)}</span>
                          </button>
                        </li>
                      ))}
                    </ul>
                    {waiting.length > 4 && <p>And {plural(waiting.length - 4, 'more', 'more')}.</p>}
                    <div className="ask-row">
                      <button type="button" className="secondary" aria-keyshortcuts="s" onClick={() => settle()}>
                        Settle them one by one <kbd>S</kbd>
                      </button>
                    </div>
                  </section>
                )}
                {doubles.map((double) => {
                  const papers = double.ids.flatMap((id) => byId.get(id) ?? []);
                  return (
                    <article className="ask" role="article" key={double.ids.join(',')} aria-label="Is this one payment?">
                      <h3>Is this one payment?</h3>
                      <p>{double.reason}</p>
                      <ul>
                        {papers.map((p) => (
                          <li key={p.id}>
                            <button type="button" onClick={() => onLook(p.id)} aria-label={`Look at the ${p.docKind} from ${shopOf(p)}, ${dayOf(p)}`}>
                              <span>{shopOf(p)}<small>{dayOf(p)} · {p.docKind === 'unknown' ? 'payment' : p.docKind}</small></span>
                              <span>{amountOf(p, hidden)}</span>
                            </button>
                          </li>
                        ))}
                      </ul>
                      <div className="ask-row">
                        <button type="button" className="secondary" onClick={() => void decide(double, 'same')}>Yes, count it once</button>
                        <button type="button" className="secondary" onClick={() => void decide(double, 'different')}>No, {papers.length} payments</button>
                      </div>
                    </article>
                  );
                })}
              </>
            )}
          </aside>
          {book.papers.length > 0 && <aside className="mp-tools" aria-label="The receipt">
            {view === 'month' && (
              <div>
                <h2 className="side-title">Group the month</h2>
                {seg('Group the month', layout, [['list', 'Every paper', ''], ['drawer', 'By drawer', ''], ['shop', 'By shop', '']], (v) => { setLayout(v); setChosen(null); })}
              </div>
            )}
            <div>
              <h2 className="side-title">Keep a copy</h2>
              <div className="mp-copy">
                {core.print && <button type="button" className="secondary" aria-disabled={hidden} aria-keyshortcuts={shortcut('P')} onClick={print}>Print</button>}
                {core.savePdf && <button type="button" className="secondary" aria-disabled={hidden} onClick={savePdf}>Save PDF</button>}
                <button type="button" className="secondary" aria-disabled={hidden} onClick={saveCsv}>Save CSV</button>
              </div>
              {hidden && <p className="mp-quiet">{core.print ? 'Uncover the amounts to print or save.' : 'Uncover the amounts to save.'}</p>}
            </div>
            <p className="mp-keys">
              <kbd>←</kbd> <kbd>→</kbd> {view} · <kbd>↑</kbd> <kbd>↓</kbd> lines · <kbd>Y</kbd> {view === 'year' ? 'month' : 'year'} · <kbd>I</kbd> money in · <kbd>H</kbd> cover
            </p>
          </aside>}
        </div>
      )}
      <div className="money-lip" aria-hidden="true" />
      <Slip slip={said} onDone={hush} onUndo={() => void undo()} />
    </div>
  );
}
