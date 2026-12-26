import { useEffect, useRef } from 'react';
import type { Lead, ReminderKind } from './ipc';
import { useReminders, type RemindersStore } from './store';

const KINDS: [ReminderKind, string, string][] = [
  ['bills', 'Bills', 'bills'],
  ['warranties', 'Warranties', 'warranties'],
  ['ids', 'IDs', 'ids'],
  ['passports', 'Passports', 'ids'],
  ['medical', 'Medical', 'medical'],
  ['important', 'Important', 'important'],
];

const CHOICES: Lead[][] = [
  [{ days: 0 }],
  [{ days: 1 }, { days: 0 }],
  [{ days: 3 }, { days: 0 }],
  [{ days: 7 }],
  [{ days: 14 }],
  [{ days: 30 }],
  [{ days: 90 }],
  [{ months: 6 }],
];

export function leadWords(before: Lead[]): string {
  const one = (lead: Lead) => {
    if ('months' in lead) return `${lead.months} ${lead.months === 1 ? 'month' : 'months'} before`;
    if (lead.days === 0) return 'on the day';
    if (lead.days === 7) return '1 week before';
    if (lead.days === 14) return '2 weeks before';
    return `${lead.days} ${lead.days === 1 ? 'day' : 'days'} before`;
  };
  const words = before.map(one).join(' and ');
  return words.charAt(0).toUpperCase() + words.slice(1);
}

export const DENIED =
  'Desktop notifications are off for Ligpit. Reminders still show here. You can turn them on in your system settings.';

/** When to be told, for each kind of paper, on a sheet beside the list. */
export const HIDDEN_START_LINE = 'Ligpit starts hidden, so notices can reach you.';

export function ReminderTimes({ store, onClose }: { store: RemindersStore; onClose: () => void }) {
  const { settings, asking, login, loginBusy, loginError } = useReminders(store);
  const title = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    title.current?.focus();
    void store.loadSettings();
    void store.loadLogin();
  }, [store]);
  const on = !!settings?.notices;
  const blocked = on && settings.permission === 'denied';
  const loginOn = !!login?.enabled;
  return (
    <section
      className="times"
      aria-labelledby="times-title"
      onKeyDown={(event) => {
        if (event.key !== 'Escape') return;
        // Escape puts the sheet away first; a second one goes back to the desk.
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }}
    >
      <h2 id="times-title" ref={title} tabIndex={-1}>When to tell you</h2>
      {!settings && <p className="fine">Ligpit couldn’t read these settings.</p>}
      {settings && (
        <>
          <button type="button" role="switch" aria-checked={on} aria-disabled={asking} className="switch" onClick={() => void store.setNotices(!on)}>
            <span>Show notices on this computer</span>
            <i aria-hidden="true" />
          </button>
          <p className={blocked ? 'times-blocked' : 'fine'} role="status">
            {asking
              ? 'Waiting for your system’s answer.'
              : blocked
                ? DENIED
                : on && settings.permission === 'granted'
                  ? 'On. Notices appear only while Ligpit is running.'
                  : 'Notices appear only while Ligpit is running. Reminders show in this list either way.'}
          </p>
          <button
            type="button"
            role="switch"
            aria-checked={loginOn}
            aria-disabled={loginBusy || !login}
            className="switch"
            onClick={() => void store.setLogin(!loginOn)}
          >
            <span>Start when I log in</span>
            <i aria-hidden="true" />
          </button>
          <p className={loginError ? 'times-blocked' : 'fine'} role="status">
            {loginError ?? HIDDEN_START_LINE}
          </p>
          <ul>
            {KINDS.map(([kind, name, shelf]) => {
              const now = JSON.stringify(settings.times[kind]);
              const choices = CHOICES.some((c) => JSON.stringify(c) === now) ? CHOICES : [...CHOICES, settings.times[kind]];
              return (
                <li key={kind} className={`p-${shelf}`}>
                  <label htmlFor={`lead-${kind}`}>{name}</label>
                  <select
                    id={`lead-${kind}`}
                    value={now}
                    onChange={(e) => void store.setTimes(kind, JSON.parse(e.target.value) as Lead[])}
                    // The list stays native. On Windows keys from an open list still bubble to the page;
                    // keeping them on the select stops a page arrow key from acting on the list behind it.
                    onKeyDown={(event) => {
                      if (event.key !== 'Escape') event.stopPropagation();
                    }}
                  >
                    {choices.map((c) => (
                      <option key={JSON.stringify(c)} value={JSON.stringify(c)}>{leadWords(c)}</option>
                    ))}
                  </select>
                </li>
              );
            })}
          </ul>
        </>
      )}
    </section>
  );
}
