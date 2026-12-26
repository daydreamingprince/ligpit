import { useEffect } from 'react';
import { dueWords, msUntilNextLocalMidnight, todayIso } from './dates';
import { Leaf } from './Leaf';
import { useReminders, type RemindersStore } from './store';
import './reminders.css';

/** The day calendar standing on the cabinet. It is not there when nothing is due soon. */
export function DeskCalendar({ store, onOpen, visible = true }: { store: RemindersStore; onOpen: () => void; visible?: boolean }) {
  const { soon, today } = useReminders(store);
  // Ligpit can stay open past midnight, when "today" becomes "overdue".
  // A hidden window keeps no timer; showing it refreshes the day first.
  useEffect(() => {
    if (!visible) return;
    const refresh = () => {
      if (todayIso() !== store.getState().today) void store.load();
    };
    refresh();
    let timer: ReturnType<typeof setTimeout>;
    const arm = () => {
      timer = setTimeout(() => {
        refresh();
        arm();
      }, Math.min(msUntilNextLocalMidnight(), 60_000));
    };
    arm();
    return () => clearTimeout(timer);
  }, [store, visible]);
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
