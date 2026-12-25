// The pretend core for reminders, for the development page and tests. Every name here is invented.
import { SHELVES, type FileView, type ReminderKind, type ReminderRow, type ReminderSettings, type Shelf } from '../../lib/ipc';
import { titleFromFilename } from '../desk/format';
import { addDays, isDate, todayIso } from './dates';
import type { Lead, PermissionState } from './ipc';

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
  /** The pretend computer's live login start entry. Tests may change it directly. */
  loginStart?: boolean;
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

const KINDS: ReminderKind[] = ['bills', 'warranties', 'ids', 'passports', 'medical', 'important'];
const MAX_FIELD_BYTES = 8 * 1024;
const COMING_UP_DAYS = 30;

/** A made-up 64-character number, so a pretend paper has the same shape as a real one. */
const madeUpSha = (name: string) => {
  let out = '';
  for (const ch of name) out += ch.charCodeAt(0).toString(16).padStart(2, '0');
  return out.slice(0, 64).padEnd(64, '0');
};

/** Standalone test papers are made-up hex numbers that spell their own art and id. */
const isFakeTestPaper = (sha: string) => {
  if (!/^[0-9a-f]{64}$/.test(sha)) return false;
  let text = '';
  for (let i = 0; i < 64; i += 2) {
    const byte = Number.parseInt(sha.slice(i, i + 2), 16);
    if (byte === 0) break;
    text += String.fromCharCode(byte);
  }
  return /^(warranty|receipt|bill|idcard|medical|letter|photo|crumpled|locked|longReceipt)-\d+$/.test(text);
};

const refuse = (code: string, message: string) => Promise.reject({ code, message });
const invalidSha = () => refuse('invalidSha', "That paper's number isn't valid.");
const invalidDate = (message = 'Enter a date as YYYY-MM-DD.') => refuse('invalidDate', message);
const invalidTimes = (message = 'Choose a supported time before the date.') => refuse('invalidTimes', message);
const noReminder = () => refuse('noReminder', 'This paper has no reminder.');
const nothingToUndo = () => refuse('nothingToUndo', "There's nothing to undo.");
const notFound = () => refuse('notFound', "This file isn't in the index any more.");

const displayTitle = (file: { filename: string; store?: string | null; item?: string | null }) => {
  const item = (file.item ?? '').trim();
  const store = (file.store ?? '').trim();
  const raw = item && store
    ? (item.toLocaleLowerCase() === store.toLocaleLowerCase() ? item : `${item}, ${store}`)
    : item || store || titleFromFilename(file.filename);
  return raw.trim() || 'Untitled paper';
};

type Row = {
  sha256: string;
  path: string;
  title: string;
  shelf: Shelf | null;
  dueDate: string | null;
  state: 'none' | 'pending' | 'snoozed' | 'done';
  note: string | null;
  snoozedUntil: string | null;
};

const publicRow = (row: Row): ReminderRow => ({
  sha256: row.sha256,
  path: row.path,
  title: row.title,
  shelf: row.shelf,
  dueDate: row.dueDate!,
  state: row.state,
  note: row.note,
});

const cloneSettings = (settings: ReminderSettings): ReminderSettings => ({
  notices: settings.notices,
  permission: settings.permission,
  times: Object.fromEntries(KINDS.map((kind) => [kind, settings.times[kind].map((lead) => ({ ...lead }))])) as ReminderSettings['times'],
});

const validLeads = (before: unknown): before is Lead[] => {
  if (!Array.isArray(before) || before.length > 16) return false;
  const seen = new Set<string>();
  for (const raw of before) {
    if (!raw || typeof raw !== 'object') return false;
    const keys = Object.keys(raw);
    if (keys.length !== 1) return false;
    const lead = raw as Record<string, unknown>;
    let key: string;
    if (keys[0] === 'days') {
      const days = lead.days;
      if (typeof days !== 'number' || !Number.isInteger(days) || days < 0 || days > 3650) return false;
      key = `d${days}`;
    } else if (keys[0] === 'months') {
      const months = lead.months;
      if (typeof months !== 'number' || !Number.isInteger(months) || months < 1 || months > 120) return false;
      key = `m${months}`;
    } else {
      return false;
    }
    if (seen.has(key)) return false;
    seen.add(key);
  }
  return true;
};

export function fakeReminders(seed: FakeReminders = {}, listShelf: (shelf: Shelf) => FileView[] = () => []) {
  const taken = new Map<Shelf, number>();
  const today = todayIso();
  // Each line belongs to a paper that is really in the pretend drawer, so it can be opened.
  const rows: Row[] = (seed.items ?? []).map((item) => {
    const files = listShelf(item.shelf);
    const at = taken.get(item.shelf) ?? 0;
    taken.set(item.shelf, at + 1);
    const file = files[at % Math.max(1, files.length)];
    return {
      sha256: file && at < files.length ? file.sha256 : madeUpSha(`made-up-${item.shelf}-${at}`),
      path: file?.path ?? `${item.shelf}/paper.pdf`,
      title: item.title,
      shelf: item.shelf,
      dueDate: addDays(today, item.in),
      state: 'pending',
      note: item.note ?? null,
      snoozedUntil: null,
    };
  });
  let settings: ReminderSettings = {
    notices: seed.notices ?? false,
    permission: seed.permission ?? 'prompt',
    times: cloneSettings({ notices: false, permission: 'prompt', times: PROPOSED_TIMES }).times,
  };
  const doneUndo = new Map<string, { state: 'pending' | 'snoozed'; snoozedUntil: string | null }>();
  const snoozeUndo = new Map<string, { state: 'pending' | 'snoozed'; snoozedUntil: string | null }>();

  const find = (sha256: string) => rows.find((r) => r.sha256 === sha256);
  const findFile = (sha256: string): { file: FileView; shelf: Shelf } | null => {
    for (const shelf of SHELVES) {
      const file = listShelf(shelf).find((f) => f.sha256 === sha256);
      if (file) return { file, shelf };
    }
    return null;
  };
  const knownSha = (raw: unknown): { sha: string } | { error: Promise<never> } => {
    const sha = String(raw ?? '').trim();
    if (!/^[0-9a-f]{64}$/.test(sha)) return { error: invalidSha() as Promise<never> };
    return { sha };
  };
  /** A paper with no saved reminder is a real paper only if its row or drawer file is known. */
  const paperWithoutReminder = (sha: string) =>
    find(sha) || findFile(sha) || isFakeTestPaper(sha);
  const open = (day: string, horizon?: number) => {
    const windowEnd = horizon === undefined ? undefined : addDays(day, horizon);
    return rows
      .filter((r) => (r.state === 'pending' || r.state === 'snoozed') && r.dueDate !== null)
      .filter((r) => !(r.state === 'snoozed' && r.snoozedUntil !== null && r.snoozedUntil > day))
      .filter((r) => windowEnd === undefined
        || r.dueDate! <= windowEnd
        || (r.state === 'snoozed' && r.snoozedUntil !== null && r.snoozedUntil <= windowEnd))
      .sort((a, b) => {
        const aOverdue = a.dueDate! < day;
        const bOverdue = b.dueDate! < day;
        return Number(bOverdue) - Number(aOverdue)
          || a.dueDate!.localeCompare(b.dueDate!)
          || a.sha256.localeCompare(b.sha256)
          || a.path.localeCompare(b.path);
      })
      .map(publicRow);
  };
  const upsertFromFile = (sha: string, dueDate: string, note: string | null) => {
    const existing = find(sha);
    if (existing) {
      existing.dueDate = dueDate;
      existing.note = note;
      existing.state = 'pending';
      existing.snoozedUntil = null;
      return existing;
    }
    const found = findFile(sha);
    const row: Row = found
      ? {
          sha256: sha,
          path: found.file.path,
          title: displayTitle(found.file),
          shelf: found.shelf,
          dueDate,
          state: 'pending',
          note,
          snoozedUntil: null,
        }
      : {
          sha256: sha,
          path: 'paper.pdf',
          title: 'Untitled paper',
          shelf: null,
          dueDate,
          state: 'pending',
          note,
          snoozedUntil: null,
        };
    rows.push(row);
    return row;
  };

  return {
    coming_up: (a: Record<string, unknown>) => {
      const day = String(a.today ?? '');
      if (!isDate(day)) return invalidDate();
      return open(day, COMING_UP_DAYS);
    },
    list_reminders: (a: Record<string, unknown>) => {
      const day = String(a.today ?? '');
      if (!isDate(day)) return invalidDate();
      return open(day);
    },
    set_reminder: (a: Record<string, unknown>) => {
      const checked = knownSha(a.sha256);
      if ('error' in checked) return checked.error;
      const dueDate = String(a.dueDate ?? '');
      if (!isDate(dueDate)) return invalidDate();
      const noteText = a.note === null || a.note === undefined ? '' : String(a.note).trim();
      const note = noteText === '' ? null : noteText;
      if (note !== null && (new TextEncoder().encode(note).length > MAX_FIELD_BYTES || note.includes('\0'))) {
        return refuse('invalidNote', 'That note is too long or has an unsupported character.');
      }
      if (!paperWithoutReminder(checked.sha)) return notFound();
      upsertFromFile(checked.sha, dueDate, note);
      doneUndo.delete(checked.sha);
      snoozeUndo.delete(checked.sha);
      return null;
    },
    remove_reminder: (a: Record<string, unknown>) => {
      const checked = knownSha(a.sha256);
      if ('error' in checked) return checked.error;
      const row = find(checked.sha);
      if (!row) {
        if (findFile(checked.sha)) return noReminder();
        if (isFakeTestPaper(checked.sha)) return null;
        return notFound();
      }
      if (row.state === 'none' && row.dueDate === null && row.note === null && row.snoozedUntil === null) {
        return noReminder();
      }
      row.dueDate = null;
      row.note = null;
      row.snoozedUntil = null;
      row.state = 'none';
      doneUndo.delete(checked.sha);
      snoozeUndo.delete(checked.sha);
      return null;
    },
    snooze_reminder: (a: Record<string, unknown>) => {
      const checked = knownSha(a.sha256);
      if ('error' in checked) return checked.error;
      const until = String(a.until ?? '');
      if (!isDate(until)) return invalidDate();
      if (until <= todayIso()) return invalidDate('Choose a date after today.');
      const row = find(checked.sha);
      if (!row) {
        if (findFile(checked.sha) || isFakeTestPaper(checked.sha)) return noReminder();
        return notFound();
      }
      if (row.dueDate === null || (row.state !== 'pending' && row.state !== 'snoozed')) return noReminder();
      snoozeUndo.set(checked.sha, { state: row.state, snoozedUntil: row.snoozedUntil });
      row.state = 'snoozed';
      row.snoozedUntil = until;
      return null;
    },
    done_reminder: (a: Record<string, unknown>) => {
      const checked = knownSha(a.sha256);
      if ('error' in checked) return checked.error;
      const row = find(checked.sha);
      if (!row) {
        if (findFile(checked.sha) || isFakeTestPaper(checked.sha)) return noReminder();
        return notFound();
      }
      if (row.state === 'done') {
        if (row.dueDate === null) return noReminder();
        return null;
      }
      if (row.dueDate === null || (row.state !== 'pending' && row.state !== 'snoozed')) return noReminder();
      doneUndo.set(checked.sha, { state: row.state, snoozedUntil: row.snoozedUntil });
      row.state = 'done';
      return null;
    },
    undo_done: (a: Record<string, unknown>) => {
      const checked = knownSha(a.sha256);
      if ('error' in checked) return checked.error;
      const row = find(checked.sha);
      if (!row) {
        if (findFile(checked.sha) || isFakeTestPaper(checked.sha)) return nothingToUndo();
        return notFound();
      }
      const snapshot = doneUndo.get(checked.sha);
      if (snapshot) {
        row.state = snapshot.state;
        row.snoozedUntil = snapshot.snoozedUntil;
        doneUndo.delete(checked.sha);
        return null;
      }
      if (row.state !== 'done' || row.dueDate === null) return nothingToUndo();
      row.state = row.snoozedUntil !== null ? 'snoozed' : 'pending';
      return null;
    },
    undo_snooze: (a: Record<string, unknown>) => {
      const checked = knownSha(a.sha256);
      if ('error' in checked) return checked.error;
      const row = find(checked.sha);
      if (!row) {
        if (findFile(checked.sha) || isFakeTestPaper(checked.sha)) return nothingToUndo();
        return notFound();
      }
      const snapshot = snoozeUndo.get(checked.sha);
      if (row.state !== 'snoozed' || !snapshot) return nothingToUndo();
      row.state = snapshot.state;
      row.snoozedUntil = snapshot.snoozedUntil;
      snoozeUndo.delete(checked.sha);
      return null;
    },
    get_reminder_settings: () => cloneSettings(settings),
    set_reminder_notices: (a: Record<string, unknown>) => {
      settings = { ...settings, notices: a.notices === true };
      return cloneSettings(settings);
    },
    set_reminder_times: (a: Record<string, unknown>) => {
      const kind = a.kind as ReminderKind;
      if (!KINDS.includes(kind)) return invalidTimes('Choose a reminder type.');
      const before = a.before;
      if (!validLeads(before)) return invalidTimes();
      settings = {
        ...settings,
        times: { ...settings.times, [kind]: before.map((lead) => ({ ...lead })) },
      };
      return cloneSettings(settings);
    },
    request_notification_permission: () => {
      const permission = seed.answer ?? 'granted';
      settings = { ...settings, permission };
      return permission;
    },
    login_start_get: () => ({ enabled: seed.loginStart === true }),
    login_start_set: (a: Record<string, unknown>) => {
      seed.loginStart = a.enabled === true;
      return { enabled: seed.loginStart === true };
    },
  };
}
