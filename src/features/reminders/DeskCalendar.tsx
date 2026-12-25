import { useEffect } from 'react';
import { dueWords, todayIso } from './dates';
import { Leaf } from './Leaf';
import { useReminders, type RemindersStore } from './store';
import './reminders.css';

/** The day calendar standing on the cabinet. It is not there when nothing is due soon. */
export function DeskCalendar({ store, onOpen }: { store: RemindersStore; onOpen: () => void }) {
  const { soon, today } = useReminders(store);
  // Ligpit can stay open past midnight, when "today" becomes "overdue".
  useEffect(() => {
    const timer = setInterval(() => {
      if (todayIso() !== store.getState().today) void store.load();
    }, 60_000);
    return () => clearInterval(timer);
  }, [store]);
  const first = soon[0];
  if (!first) return null;
  const due = dueWords(first.dueDate, today, first.shelf);
  const more = soon.length - 1;
  return (
    <button
      type="button"
      className={`deskcal${more ? ' stacked' : ''}`}
      data-keep-focus
      aria-label={`Coming Up: ${first.title}. ${due}.${more ? ` ${more} more.` : ''} Open the list.`}
      onClick={onOpen}
    >
      <Leaf date={first.dueDate} today={today} shelf={first.shelf} />
      <span className="deskcal-slip">
        <b>{first.title}</b>
        <span className="deskcal-due">{due}</span>
        {more > 0 && <span className="deskcal-more">{more} more</span>}
      </span>
    </button>
  );
}
