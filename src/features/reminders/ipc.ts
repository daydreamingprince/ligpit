// The reminder commands live in src/lib/ipc.ts with the other real-core calls.
export {
  comingUp, doneReminder, getReminderSettings, listReminders, removeReminder,
  requestNotificationPermission, setReminder, setReminderNotices, setReminderTimes,
  snoozeReminder, undoDone, undoSnooze,
} from '../../lib/ipc';
export type { Lead, PermissionState, ReminderKind, ReminderRow, ReminderSettings } from '../../lib/ipc';
