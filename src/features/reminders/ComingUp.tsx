import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { PlaceHead } from '../shell/PlaceHead';
import { shortcut } from '../shell/platform';
import { addDays, daysUntil, dueWords, isDate, shortDate } from './dates';
import type { ReminderRow } from './ipc';
import { Leaf } from './Leaf';
import { ReminderTimes } from './ReminderTimes';
import { useReminders, type RemindersStore } from './store';
import './reminders.css';

export interface Group {
  title: 'Overdue' | 'This week' | 'Later';
  days: { date: string; rows: ReminderRow[] }[];
  count: number;
}

/** Overdue, the next seven days, and the rest, with papers due the same day kept together. */
export function group(rows: ReminderRow[], today: string): Group[] {
  const groups: Group[] = (['Overdue', 'This week', 'Later'] as const).map((title) => ({ title, days: [], count: 0 }));
  for (const row of [...rows].sort((a, b) => a.dueDate.localeCompare(b.dueDate))) {
    const left = daysUntil(today, row.dueDate);
    const into = groups[left < 0 ? 0 : left < 7 ? 1 : 2]!;
    const last = into.days[into.days.length - 1];
    if (last?.date === row.dueDate) last.rows.push(row);
    else into.days.push({ date: row.dueDate, rows: [row] });
    into.count += 1;
  }
  return groups.filter((g) => g.count);
}

const stampTime = () =>
  window.matchMedia && !window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 520 : 0;

type Open = { sha256: string; what: 'later' | 'date' } | null;

function Item({ row, today, open, onOpen, store, onLook }: {
  row: ReminderRow;
  today: string;
  open: Open;
  onOpen: (open: Open) => void;
  store: RemindersStore;
  onLook: (id: number) => void;
}) {
  const [date, setDate] = useState('');
  const [stamped, setStamped] = useState(false);
  const [leaving, setLeaving] = useState(false);
  const later = useRef<HTMLButtonElement>(null);
  const change = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const what = open?.sha256 === row.sha256 ? open.what : null;
  const bill = row.shelf === 'Bills';
  const verb = bill ? 'Paid' : 'Done';
  const overdue = row.dueDate < today;

  useEffect(() => {
    if (what) menu.current?.querySelector<HTMLElement>('button, input')?.focus();
  }, [what]);

  const restoreFocus = () => {
    const active = document.activeElement;
    const inside = !!menu.current && !!active && menu.current.contains(active);
    const lost = !active || active === document.body || active === document.documentElement;
    if (inside || lost) (what === 'date' ? change : later).current?.focus();
  };
  const close = () => {
    restoreFocus();
    onOpen(null);
  };
  const toggle = (next: 'later' | 'date') => {
    setDate(next === 'date' ? row.dueDate : addDays(today, 14));
    onOpen(what === next ? null : { sha256: row.sha256, what: next });
  };
  const finish = async () => {
    const wait = stampTime();
    setStamped(true);
    // The stamp lands, then the slip is lifted off. Nothing else waits for it.
    await new Promise((done) => setTimeout(done, wait * 0.65));
    setLeaving(wait > 0);
    await new Promise((done) => setTimeout(done, wait * 0.35));
    if (!(await store.done(row))) {
      setStamped(false);
      setLeaving(false);
    }
  };
  const putOff = (until: string) => {
    restoreFocus();
    onOpen(null);
    void store.putOff(row, until);
  };
  const look = async () => {
    const id = await store.paperId(row);
    if (id !== null) onLook(id);
  };
  const usable = isDate(date) && (what === 'date' || date > today);

  return (
    <li className={`due p-${(row.shelf ?? 'none').toLowerCase()}${overdue ? ' over' : ''}${stamped ? ' stamped' : ''}${leaving ? ' leaving' : ''}`}>
      <button type="button" className="due-open" onClick={() => void look()}>
        <span className="due-title">{row.title}</span>
        <span className="due-when">
          <span className="due-shelf">{row.shelf ?? 'Inbox'}</span>
          <span>{dueWords(row.dueDate, today, row.shelf)}</span>
        </span>
        {row.note && <span className="due-note">{row.note}</span>}
        <span className="sr">Open the paper</span>
      </button>
      <div className="due-acts">
        <button type="button" className="secondary" aria-label={`${verb}: ${row.title}`} aria-disabled={stamped} onClick={() => !stamped && void finish()}>
          {verb}
        </button>
        <button ref={later} type="button" className="tb" aria-expanded={what === 'later'} aria-label={`Remind me later: ${row.title}`} onClick={() => toggle('later')}>
          Later
        </button>
        <button ref={change} type="button" className="tb" aria-expanded={what === 'date'} aria-label={`Change the date: ${row.title}`} onClick={() => toggle('date')}>
          Change date
        </button>
      </div>
      {what && (
        <div
          ref={menu}
          className="due-more"
          role="group"
          aria-label={what === 'later' ? 'Remind me again' : 'The right date on this paper'}
          onKeyDown={(event) => {
            if (event.key !== 'Escape') return;
            event.preventDefault();
            event.stopPropagation();
            close();
          }}
        >
          {what === 'later' && ([['Tomorrow', 1], ['In 3 days', 3], ['In 1 week', 7]] as const).map(([label, days]) => (
            <button key={days} type="button" className="secondary" onClick={() => putOff(addDays(today, days))}>
              {label} <small className="mono">{shortDate(addDays(today, days), today)}</small>
            </button>
          ))}
          <form
            onSubmit={(event) => {
              event.preventDefault();
              if (!usable) return;
              if (what === 'later') return putOff(date);
              restoreFocus();
              onOpen(null);
              void store.changeDate(row, date);
            }}
          >
            <label>
              {what === 'later' ? 'Or on' : 'Right date'}
              <input type="date" value={date} min={what === 'later' ? addDays(today, 1) : undefined} onChange={(e) => setDate(e.target.value)} />
            </label>
            <button type="submit" className="secondary" disabled={!usable}>
              {what === 'later' ? 'Put off' : 'Save date'}
            </button>
          </form>
        </div>
      )}
      {stamped && (
        <span className="due-stamp stamp" aria-hidden="true">
          {verb}
          <small>{shortDate(today, today)}</small>
        </span>
      )}
    </li>
  );
}

/** Everything with a date, in place of the desk. */
export function ComingUp({ store, onBack, onLook }: { store: RemindersStore; onBack: () => void; onLook: (id: number) => void }) {
  const { rows, today, failed, message } = useReminders(store);
  const [open, setOpen] = useState<Open>(null);
  const [times, setTimes] = useState(false);
  const timesButton = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const slip = useRef<HTMLDivElement>(null);
  const hadFocus = useRef(false);

  // Arriving in a place puts the keyboard where the work starts: its search field, else the
  // first thing in its list, else the page itself. Never "Back to desk".
  const page = useRef<HTMLDivElement>(null);
  const arrived = useRef(false);
  const openingFocus = useRef<Element | null>(null);
  if (openingFocus.current === null) openingFocus.current = document.activeElement;
  useEffect(() => {
    if (arrived.current) return;
    if (!rows) return page.current?.focus();
    arrived.current = true;
    // Unless the person has already gone somewhere else while the list was coming.
    const at = document.activeElement;
    if (at === openingFocus.current || at?.matches('body, .win, .coming')) {
      (list.current?.querySelector<HTMLElement>('.due-open') ?? page.current)?.focus();
    }
  }, [rows]);

  useEffect(() => {
    void store.load();
    return store.dismiss;
  }, [store]);

  useEffect(() => {
    if (!message) return;
    let timer: ReturnType<typeof setTimeout>;
    const hide = () => {
      if (slip.current?.matches(':hover, :focus-within')) timer = setTimeout(hide, 2000);
      else store.dismiss();
    };
    timer = setTimeout(hide, 8000);
    return () => clearTimeout(timer);
  }, [message, store]);

  // A line that leaves the list must not take the keyboard with it.
  useEffect(() => {
    if (hadFocus.current && document.activeElement?.matches('body, .win')) {
      (list.current?.querySelector<HTMLElement>('.due-open') ?? page.current)?.focus();
    }
  }, [rows]);

  useEffect(() => {
    const keys = (event: globalThis.KeyboardEvent) => {
      const command = event.metaKey || event.ctrlKey;
      const field = event.target instanceof HTMLElement && event.target.matches('input, textarea, select');
      const over = document.querySelector('[role="dialog"]');
      if (command && event.key.toLowerCase() === 'z' && !event.shiftKey && !field && !over) {
        // Here Undo means the last Paid or Later, never a filing behind this list.
        event.preventDefault();
        if (!event.repeat) void store.undo();
      }
    };
    window.addEventListener('keydown', keys, true);
    return () => window.removeEventListener('keydown', keys, true);
  }, [store]);

  const move = (event: KeyboardEvent) => {
    const by = event.key === 'ArrowDown' || event.key === 'j' ? 1 : event.key === 'ArrowUp' || event.key === 'k' ? -1 : 0;
    const target = event.target as HTMLElement;
    if (!by || event.metaKey || event.ctrlKey || !target.matches('.due-open')) return;
    const all = [...list.current!.querySelectorAll<HTMLElement>('.due-open')];
    const next = all[all.indexOf(target) + by];
    event.preventDefault();
    event.stopPropagation();
    next?.focus();
  };

  const groups = rows ? group(rows, today) : [];

  return (
    <div
      className="coming"
      role="region"
      aria-label="Coming Up"
      tabIndex={-1}
      ref={page}
      onFocus={() => (hadFocus.current = true)}
    >
      <PlaceHead
        title="Coming Up"
        onBack={onBack}
        actions={
          <button ref={timesButton} type="button" className="tb" aria-expanded={times} onClick={() => setTimes(!times)}>
            When to tell you
          </button>
        }
      >
        {!!rows?.length && (
          <span className="mono coming-count">
            {rows.length === 1 ? '1 date' : `${rows.length} dates`}
            {groups[0]?.title === 'Overdue' && <> · <b>{groups[0].count} overdue</b></>}
          </span>
        )}
      </PlaceHead>
      <div className="coming-body">
        <div className="coming-list" ref={list} onKeyDown={move}>
          {failed && <p className="coming-failed" role="alert">Ligpit couldn’t read your reminders. Your files are unchanged.</p>}
          {rows?.length === 0 && !failed && (
            <div className="coming-empty">
              <Leaf date={today} today={today} shelf={null} />
              <h2>Nothing to remind you about.</h2>
              <p>Open a drawer, choose a paper, then Add a reminder.</p>
            </div>
          )}
          {groups.map((g) => (
            <section key={g.title} aria-label={g.title} className={g.title === 'Overdue' ? 'overdue' : undefined}>
              <h2>
                {g.title} <span className="mono">{g.count}</span>
              </h2>
              {g.days.map((day) => (
                <div className={`day${day.rows.length > 1 ? ' several' : ''}`} key={day.date}>
                  <Leaf date={day.date} today={today} shelf={day.rows.every((r) => r.shelf === day.rows[0]!.shelf) ? day.rows[0]!.shelf : null} />
                  <ul>
                    {day.rows.map((row) => (
                      <Item key={`${row.sha256}-${row.dueDate}`} row={row} today={today} open={open} onOpen={setOpen} store={store} onLook={onLook} />
                    ))}
                  </ul>
                </div>
              ))}
            </section>
          ))}
        </div>
        {times && (
          <ReminderTimes
            store={store}
            onClose={() => {
              setTimes(false);
              timesButton.current?.focus();
            }}
          />
        )}
      </div>
      <div ref={slip} className={`slip coming-slip${message ? ' on' : ''}`} role="status">
        {message?.text}
        {message?.undo && (
          <button type="button" className="slip-act" onClick={() => void store.undo()}>
            Undo <kbd>{shortcut('Z')}</kbd>
          </button>
        )}
      </div>
    </div>
  );
}
