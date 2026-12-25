// The reminder commands live in src/lib/ipc.ts with the other real-core calls.
export {
  comingUp, doneReminder, getLoginStart, getReminderSettings, listReminders, removeReminder,
  requestNotificationPermission, setLoginStart, setReminder, setReminderNotices, setReminderTimes,
  snoozeReminder, undoDone, undoSnooze,
} from '../../lib/ipc';
export type { Lead, LoginStartState, PermissionState, ReminderKind, ReminderRow, ReminderSettings } from '../../lib/ipc';
