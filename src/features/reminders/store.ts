// What is due, and what can be done about it. Kept outside React, like the desk's store.
import { useSyncExternalStore } from 'react';
import { listInbox, listShelf } from '../../lib/ipc';
import { shortDate, todayIso } from './dates';
import { getLoginStart } from '../../lib/ipc';
import {
  comingUp, doneReminder, getReminderSettings, listReminders, requestNotificationPermission, setLoginStart, setReminder,
  setReminderNotices, setReminderTimes, snoozeReminder, undoDone, undoSnooze,
  type Lead, type LoginStartState, type ReminderKind, type ReminderRow, type ReminderSettings,
} from './ipc';

export interface Message {
  id: number;
  text: string;
  undo?: { kind: 'done' | 'snooze'; sha256: string };
}

export interface RemindersState {
  today: string;
  /** Null until the first answer. */
  rows: ReminderRow[] | null;
  /** What the calendar on the desk shows: the next 30 days. */
  soon: ReminderRow[];
  failed: boolean;
  settings: ReminderSettings | null;
  asking: boolean;
  /** The live system login start answer, read each time the panel opens. */
  login: LoginStartState | null;
  loginBusy: boolean;
  loginError: string | null;
  message: Message | null;
}

export const CHANGE_FAILED = 'That couldn’t be saved. Your files are unchanged. Try again.';
export const LOGIN_START_REFUSED = "Your computer didn't allow that change.";
export const LOGIN_START_NEEDS_APPROVAL = 'Ligpit is turned off in System Settings. Turn it on under General → Login Items.';
export const LOGIN_START_NOT_IN_APPLICATIONS = 'Ligpit must be in Applications first.';
export const LOGIN_START_UNREADABLE = "Ligpit couldn't read that setting.";

export class RemindersStore {
  private state: RemindersState = {
    today: todayIso(), rows: null, soon: [], failed: false, settings: null, asking: false,
    login: null, loginBusy: false, loginError: null, message: null,
  };
  private listeners = new Set<() => void>();
  private counter = 0;
  private asked = 0;
  private busy = new Set<string>();

  getState = () => this.state;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  private set(patch: Partial<RemindersState>) {
    this.state = { ...this.state, ...patch };
    this.listeners.forEach((listener) => listener());
  }
  private say(text: string, undo?: Message['undo']) {
    this.set({ message: { id: ++this.counter, text, undo } });
  }
  dismiss = () => this.set({ message: null });

  /** Updates the local day from the computer's clock without waiting for the folder. */
  syncToday = () => {
    const today = todayIso();
    if (today !== this.state.today) this.set({ today });
  };

  /** Reads both lists again. Only the newest answer is kept. */
  load = async () => {
    const asked = ++this.asked;
    const today = todayIso();
    try {
      const [rows, soon] = await Promise.all([listReminders(today), comingUp(today)]);
      if (asked === this.asked) this.set({ today, rows, soon, failed: false });
    } catch {
      if (asked === this.asked) this.set({ today, failed: true });
    }
  };

  loadSettings = async () => {
    try {
      this.set({ settings: await getReminderSettings() });
    } catch {
      this.set({ settings: null });
    }
  };

  /** Reads the computer's live login start state. Called each time the panel opens. */
  loadLogin = async () => {
    try {
      this.set({ login: await getLoginStart(), loginError: null });
    } catch {
      this.set({ login: null, loginError: LOGIN_START_UNREADABLE });
    }
  };

  setLogin = async (enabled: boolean) => {
    if (this.state.loginBusy || !this.state.login) return;
    this.set({ loginBusy: true, loginError: null });
    try {
      this.set({ login: await setLoginStart(enabled) });
    } catch (error) {
      const code = (error as { code?: string } | null)?.code;
      this.set({
        loginError:
          code === 'notInApplications'
            ? LOGIN_START_NOT_IN_APPLICATIONS
            : code === 'loginStartNeedsApproval'
              ? LOGIN_START_NEEDS_APPROVAL
              : LOGIN_START_REFUSED,
      });
      const actual = await getLoginStart().catch(() => null);
      this.set({ login: actual });
    } finally {
      this.set({ loginBusy: false });
    }
  };

  private async change(row: ReminderRow, work: () => Promise<void>, text: string, undo?: Message['undo']) {
    if (this.busy.has(row.sha256)) return false;
    this.busy.add(row.sha256);
    try {
      await work();
      this.say(text, undo);
      await this.load();
      return true;
    } catch {
      this.say(CHANGE_FAILED);
      return false;
    } finally {
      this.busy.delete(row.sha256);
    }
  }

  done = (row: ReminderRow) =>
    this.change(row, () => doneReminder(row.sha256), row.shelf === 'Bills' ? 'Marked paid.' : 'Marked done.', { kind: 'done', sha256: row.sha256 });

  putOff = (row: ReminderRow, until: string) =>
    this.change(row, () => snoozeReminder(row.sha256, until), `Put off to ${shortDate(until, this.state.today)}.`, { kind: 'snooze', sha256: row.sha256 });

  changeDate = (row: ReminderRow, date: string) =>
    this.change(row, () => setReminder(row.sha256, date, row.note), `Date changed to ${shortDate(date, this.state.today)}.`);

  undo = async () => {
    const undo = this.state.message?.undo;
    if (!undo) return false;
    this.set({ message: null });
    try {
      await (undo.kind === 'done' ? undoDone : undoSnooze)(undo.sha256);
      this.say('Put back.');
    } catch {
      this.say('Ligpit couldn’t undo that. Your files are unchanged.');
    }
    await this.load();
    return true;
  };

  /** Permission is asked for here and nowhere else: when the person turns notices on. */
  setNotices = async (on: boolean) => {
    if (this.state.asking) return;
    this.set({ asking: true });
    try {
      let settings = await setReminderNotices(on);
      if (on && settings.permission === 'prompt') {
        settings = { ...settings, permission: await requestNotificationPermission() };
      }
      this.set({ settings });
    } catch {
      this.say(CHANGE_FAILED);
    } finally {
      this.set({ asking: false });
    }
  };

  setTimes = async (kind: ReminderKind, before: Lead[]) => {
    try {
      this.set({ settings: await setReminderTimes(kind, before) });
    } catch {
      this.say(CHANGE_FAILED);
    }
  };

  /** The paper's number, which the preview needs. A reminder carries only its hash. */
  paperId = async (row: ReminderRow): Promise<number | null> => {
    try {
      const files = await (row.shelf ? listShelf(row.shelf) : listInbox());
      const found = files.find((file) => file.sha256 === row.sha256);
      if (found) return found.id;
    } catch {
      // Said below.
    }
    this.say('Ligpit couldn’t find that paper in your folder.');
    return null;
  };
}

export const createRemindersStore = () => new RemindersStore();
export const useReminders = (store: RemindersStore) => useSyncExternalStore(store.subscribe, store.getState);
