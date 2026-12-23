// The pretend core for reminders, for the development page and tests. Every name here is invented.
import { SHELVES, type FileView, type Shelf } from '../../lib/ipc';
import { titleFromFilename } from '../desk/format';
import { addDays, daysUntil, todayIso } from './dates';
import type { Lead, PermissionState, ReminderKind, ReminderRow, ReminderSettings } from './ipc';

export interface FakeReminder {
  title: string;
  shelf: Shelf;
  /** Days from today; negative is overdue. */
  in: number;
  note?: string;
}

export interface FakeReminders {
  items?: FakeReminder[];
  notices?: boolean;
  permission?: PermissionState;
  /** What the system answers when asked. */
  answer?: PermissionState;
}

/** The proposed times, waiting for the owner's yes. This is the one place they are written. */
export const PROPOSED_TIMES: Record<ReminderKind, Lead[]> = {
  bills: [{ days: 3 }, { days: 0 }],
  warranties: [{ days: 30 }],
  ids: [{ days: 90 }],
  passports: [{ months: 6 }],
  medical: [{ days: 7 }],
  important: [{ days: 7 }],
};

export function fakeReminders(seed: FakeReminders = {}, listShelf: (shelf: Shelf) => FileView[]) {
  const taken = new Map<Shelf, number>();
  const today = todayIso();
  // Each line belongs to a paper that is really in the pretend drawer, so it can be opened.
  const rows = (seed.items ?? []).map((item) => {
    const files = listShelf(item.shelf);
    const at = taken.get(item.shelf) ?? 0;
    taken.set(item.shelf, at + 1);
    const file = files[at % Math.max(1, files.length)];
    const row: ReminderRow & { snoozedUntil: string | null } = {
      sha256: file && at < files.length ? file.sha256 : `made-up-${item.shelf}-${at}`,
      path: file?.path ?? `${item.shelf}/paper.pdf`,
      title: item.title,
      shelf: item.shelf,
      dueDate: addDays(today, item.in),
      state: 'pending',
      note: item.note ?? null,
      snoozedUntil: null,
    };
    return row;
  });
  let settings: ReminderSettings = {
    notices: seed.notices ?? false, permission: seed.permission ?? 'prompt', times: { ...PROPOSED_TIMES },
  };
  const before = new Map<string, { state: string; snoozedUntil: string | null }>();
  const find = (sha256: unknown) => rows.find((r) => r.sha256 === sha256)!;
  const open = (day: string, horizon?: number) =>
    rows
      .filter((r) => r.state !== 'done' && !(r.snoozedUntil && r.snoozedUntil > day))
      .filter((r) => horizon === undefined || daysUntil(day, r.dueDate) <= horizon)
      .sort((a, b) => a.dueDate.localeCompare(b.dueDate))
      .map(({ snoozedUntil: _, ...row }) => ({ ...row }));
  const keep = (sha256: unknown) => {
    const row = find(sha256);
    before.set(row.sha256, { state: row.state, snoozedUntil: row.snoozedUntil });
    return row;
  };
  const restore = (a: Record<string, unknown>) => {
    Object.assign(find(a.sha256), before.get(a.sha256 as string));
    return null;
  };
  return {
    coming_up: (a: Record<string, unknown>) => open(a.today as string, 30),
    list_reminders: (a: Record<string, unknown>) => open(a.today as string),
    set_reminder: (a: Record<string, unknown>) => {
      const next = { dueDate: a.dueDate as string, note: a.note as string | null, state: 'pending', snoozedUntil: null };
      const row = find(a.sha256);
      if (row) Object.assign(row, next);
      else {
        // A first reminder on a paper already in a drawer.
        for (const shelf of SHELVES) {
          const file = listShelf(shelf).find((f) => f.sha256 === a.sha256);
          if (!file) continue;
          rows.push({ sha256: file.sha256, path: file.path, title: titleFromFilename(file.filename), shelf, ...next });
          break;
        }
      }
      return null;
    },
    remove_reminder: (a: Record<string, unknown>) => {
      const at = rows.findIndex((r) => r.sha256 === a.sha256);
      if (at >= 0) rows.splice(at, 1);
      return null;
    },
    snooze_reminder: (a: Record<string, unknown>) => {
      Object.assign(keep(a.sha256), { state: 'snoozed', snoozedUntil: a.until });
      return null;
    },
    done_reminder: (a: Record<string, unknown>) => {
      keep(a.sha256).state = 'done';
      return null;
    },
    undo_done: restore,
    undo_snooze: restore,
    get_reminder_settings: () => settings,
    set_reminder_notices: (a: Record<string, unknown>) => (settings = { ...settings, notices: a.notices as boolean }),
    set_reminder_times: (a: Record<string, unknown>) =>
      (settings = { ...settings, times: { ...settings.times, [a.kind as ReminderKind]: a.before as Lead[] } }),
    request_notification_permission: () => {
      const permission = seed.answer ?? 'granted';
      settings = { ...settings, permission };
      return permission;
    },
  };
}
