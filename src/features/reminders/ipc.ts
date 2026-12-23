// The reminder commands. Shapes follow src-tauri/src/reminders.rs, in camelCase as docs/plans/ipc.md asks.
import { invoke } from '@tauri-apps/api/core';
import type { Shelf } from '../../lib/ipc';

export interface ReminderRow {
  sha256: string;
  path: string;
  title: string;
  shelf: Shelf | null;
  /** YYYY-MM-DD */
  dueDate: string;
  /** "pending" or "snoozed" in the lists. */
  state: string;
  note: string | null;
}

export type PermissionState = 'granted' | 'denied' | 'prompt';
export type ReminderKind = 'bills' | 'warranties' | 'ids' | 'passports' | 'medical' | 'important';
/** How long before the date a notice is wanted. Zero days is the day itself. */
export type Lead = { days: number } | { months: number };

export interface ReminderSettings {
  /** Off until the person turns reminders on. */
  notices: boolean;
  permission: PermissionState;
  times: Record<ReminderKind, Lead[]>;
}

/** Overdue papers and those due within 30 days, overdue first. */
export const comingUp = (today: string) => invoke<ReminderRow[]>('coming_up', { today });
/** Every open reminder, however far off, in the same order. */
export const listReminders = (today: string) => invoke<ReminderRow[]>('list_reminders', { today });
export const setReminder = (sha256: string, dueDate: string, note: string | null) =>
  invoke<void>('set_reminder', { sha256, dueDate, note });
export const removeReminder = (sha256: string) => invoke<void>('remove_reminder', { sha256 });
export const snoozeReminder = (sha256: string, until: string) => invoke<void>('snooze_reminder', { sha256, until });
export const doneReminder = (sha256: string) => invoke<void>('done_reminder', { sha256 });
export const undoDone = (sha256: string) => invoke<void>('undo_done', { sha256 });
export const undoSnooze = (sha256: string) => invoke<void>('undo_snooze', { sha256 });
export const getReminderSettings = () => invoke<ReminderSettings>('get_reminder_settings');
export const setReminderNotices = (notices: boolean) => invoke<ReminderSettings>('set_reminder_notices', { notices });
export const setReminderTimes = (kind: ReminderKind, before: Lead[]) =>
  invoke<ReminderSettings>('set_reminder_times', { kind, before });
export const requestNotificationPermission = () => invoke<PermissionState>('request_notification_permission');
