import { formatDate } from '../desk/format';

const DAY = 86_400_000;
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const WEEKDAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];

const at = (iso: string) => Date.parse(`${iso}T00:00:00Z`);

/** Today on this computer's own calendar. */
export function todayIso(now = new Date()): string {
  const two = (n: number) => String(n).padStart(2, '0');
  return `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`;
}

export const addDays = (iso: string, days: number) => new Date(at(iso) + days * DAY).toISOString().slice(0, 10);
export const daysUntil = (today: string, iso: string) => Math.round((at(iso) - at(today)) / DAY);
export const isDate = (iso: string) => /^\d{4}-\d{2}-\d{2}$/.test(iso) && !Number.isNaN(at(iso)) && addDays(iso, 0) === iso;

export function leafParts(iso: string) {
  const date = new Date(at(iso));
  return { month: MONTHS[date.getUTCMonth()]!, day: date.getUTCDate(), weekday: WEEKDAYS[date.getUTCDay()]!, year: iso.slice(0, 4) };
}

/** "3 Jan", with the year only when it is not this year. */
export function shortDate(iso: string, today: string): string {
  const full = formatDate(iso);
  return iso.slice(0, 4) === today.slice(0, 4) ? full.slice(0, -5) : full;
}

/** "Due today", "Due in 5 days", "Was due 19 Dec". */
export function dueWords(iso: string, today: string): string {
  const days = daysUntil(today, iso);
  if (days < 0) return `Was due ${shortDate(iso, today)}`;
  if (days === 0) return 'Due today';
  if (days === 1) return 'Due tomorrow';
  if (days <= 30) return `Due in ${days} days`;
  return `Due ${shortDate(iso, today)}`;
}
