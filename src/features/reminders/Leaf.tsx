import { leafParts } from './dates';

/** A page torn off a day calendar. Only a picture: the words beside it say the date. */
export function Leaf({ date, today, shelf }: { date: string; today: string; shelf: string | null }) {
  const { month, day, weekday, year } = leafParts(date);
  return (
    <span className={`leaf${shelf ? ` p-${shelf.toLowerCase()}` : ''}`} aria-hidden="true">
      <span className="leaf-month">{month}</span>
      <span className="leaf-day">{day}</span>
      <span className="leaf-week">{year === today.slice(0, 4) ? weekday : year}</span>
    </span>
  );
}
