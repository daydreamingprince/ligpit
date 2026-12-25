// The reminder on one filed paper, written like the filing sentence: the date and the
// note are words in it that can be changed. For the open drawer; it needs only the paper.
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import type { FileView } from '../../lib/ipc';
import { formatDate, parseDate } from '../desk/format';
import { NOTES } from '../desk/messages';
import { Editable } from '../desk/Sentence';
import { shortcut } from '../shell/platform';
import { doneReminder, removeReminder, setReminder, snoozeReminder } from './ipc';
import { CHANGE_FAILED } from './store';
import './reminders.css';

interface Value {
  date: string;
  note: string | null;
  /** Saving a date opens a reminder again, so Undo has to close or snooze it once more. */
  done?: boolean;
  until?: string | null;
}

const LEADS: Partial<Record<string, string>> = {
  Bills: 'Remind me to pay by ',
  Warranties: 'Remind me when cover ends on ',
  IDs: 'Remind me before it runs out on ',
};

/** The note: a word like the others, empty until something is written. */
function Note({ value, onCommit, onDone }: { value: string; onCommit: (text: string) => void; onDone: () => void }) {
  const element = useRef<HTMLSpanElement>(null);
  const cancelled = useRef(false);
  useLayoutEffect(() => {
    const el = element.current;
    if (el && document.activeElement !== el && (el.textContent !== value || (!value && el.firstChild))) el.textContent = value;
  });
  return (
    <span
      ref={element}
      className="ed"
      contentEditable="plaintext-only"
      suppressContentEditableWarning
      role="textbox"
      tabIndex={0}
      aria-label="Note"
      data-placeholder="add a note"
      onKeyDown={(event: KeyboardEvent) => {
        if (event.key !== 'Enter' && event.key !== 'Escape') return;
        event.preventDefault();
        event.stopPropagation();
        cancelled.current = event.key === 'Escape';
        element.current?.blur();
        onDone();
      }}
      onBlur={() => {
        const text = (element.current?.textContent ?? '').replace(/\s+/g, ' ').trim();
        if (cancelled.current) element.current!.textContent = value;
        else if (text !== value) onCommit(text);
        cancelled.current = false;
      }}
    />
  );
}

interface Props {
  file: FileView;
  /** Something was saved: read the lists again. */
  onChanged?: () => void;
  /** Gives the keyboard back to the paper after Enter or Escape in a word. */
  onDone?: () => void;
}

export function ReminderEditor({ file, onChanged, onDone = () => {} }: Props) {
  const [now, setNow] = useState<Value | null>(
    file.dueDate
      ? { date: file.dueDate, note: file.reminderNote, done: file.state === 'done', until: file.state === 'snoozed' ? file.snoozedUntil : null }
      : null,
  );
  const [done, setDone] = useState(file.state === 'done');
  const [adding, setAdding] = useState(false);
  const [said, setSaid] = useState<{ text: string; undo?: { to: Value | null } } | null>(null);
  const [, redraw] = useState(0);
  const root = useRef<HTMLDivElement>(null);
  const line = useRef<Promise<void>>(Promise.resolve());
  const latest = useRef(now);
  latest.current = now;

  useEffect(() => {
    if (adding) root.current?.querySelector<HTMLElement>('[role="textbox"]')?.focus();
  }, [adding]);

  // One save at a time, in the order they were asked for.
  const save = (next: Value | null, text: string, undoable = true) => {
    line.current = line.current.then(async () => {
      const before = latest.current;
      try {
        if (next) await setReminder(file.sha256, next.date, next.note);
        else await removeReminder(file.sha256);
        if (next?.done) await doneReminder(file.sha256);
        else if (next?.until) await snoozeReminder(file.sha256, next.until);
      } catch {
        setSaid({ text: CHANGE_FAILED });
        redraw((n) => n + 1);
        return;
      }
      latest.current = next;
      setNow(next);
      setDone(!!next?.done);
      setAdding(false);
      setSaid({ text, undo: undoable ? { to: before } : undefined });
      onChanged?.();
    });
    return line.current;
  };
  const undo = () => {
    if (said?.undo) void save(said.undo.to, 'Put back.', false);
  };

  const redate = (typed: string) => {
    redraw((n) => n + 1);
    if (!typed) return setSaid(null);
    const iso = parseDate(typed);
    if (!iso) return setSaid({ text: NOTES.badDate });
    if (iso === now?.date) return;
    void save({ date: iso, note: latest.current?.note ?? null }, `Reminder set for ${formatDate(iso)}.`);
  };
  const renote = (typed: string) => {
    const value = latest.current;
    if (!value || typed === (value.note ?? '')) return;
    void save({ date: value.date, note: typed || null }, typed ? 'Note saved.' : 'Note removed.');
  };

  const dateWord = (
    <Editable
      field="remind"
      value={now ? formatDate(now.date) : ''}
      placeholder="add a date"
      doubtful={false}
      onInput={() => {}}
      onCommit={redate}
      onCancel={() => {
        if (!now) setAdding(false);
        setSaid(null);
        redraw((n) => n + 1);
      }}
      onDone={onDone}
    />
  );

  return (
    <div
      ref={root}
      className="reminder"
      role="group"
      aria-label="Reminder"
      onKeyDown={(event) => {
        const typing = (event.target as HTMLElement).getAttribute('role') === 'textbox';
        if (typing || !(event.metaKey || event.ctrlKey) || event.key.toLowerCase() !== 'z' || !said?.undo) return;
        event.preventDefault();
        event.stopPropagation();
        undo();
      }}
    >
      {!now && !adding && (
        <button type="button" className="filed-link" onClick={() => setAdding(true)}>Add a reminder</button>
      )}
      {(now || adding) && (
        <p className="sentence">
          {done && now ? <>This one is done. Its date was {dateWord}.</> : <>{LEADS[file.shelf ?? ''] ?? 'Remind me on '}{dateWord}.</>}
          {now && (
            <>
              {' '}Note: <Note value={now.note ?? ''} onCommit={renote} onDone={onDone} />
            </>
          )}
        </p>
      )}
      {now && (
        <button type="button" className="filed-link" onClick={() => void save(null, 'Reminder removed.')}>Remove reminder</button>
      )}
      <p className="reminder-said" role="status">
        {said?.text}
        {said?.undo && (
          <button type="button" className="filed-link" onClick={undo}>
            Undo <kbd>{shortcut('Z')}</kbd>
          </button>
        )}
      </p>
    </div>
  );
}
