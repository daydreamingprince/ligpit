// Small drawings made for Ligpit: 16px, 1.5px stroke, current color.
const PATHS = {
  search: 'M7 3a4 4 0 100 8 4 4 0 000-8zM10 10l3.5 3.5',
  add: 'M9 2H4v12h8V5zM8 7v5M5.5 9.5h5',
  on: 'M3 6h2l3-3v10l-3-3H3zM11 5.5c1.3 1.4 1.3 3.6 0 5',
  off: 'M3 6h2l3-3v10l-3-3H3zM10.5 6l4 4M14.5 6l-4 4',
  lock: 'M4 7h8v7H4zM6 7V5a2 2 0 014 0v2',
  info: 'M8 2a6 6 0 100 12A6 6 0 008 2zM8 7v4M8 5v.5',
  grid: 'M3 3h4v4H3zM9 3h4v4H9zM3 9h4v4H3zM9 9h4v4H9z',
  back: 'M9 3L4 8l5 5M4 8h9',
  page: 'M4 2h5l3 3v9H4zM9 2v3h3',
} as const;

export function Icon({ name }: { name: keyof typeof PATHS }) {
  return (
    <svg className="i" viewBox="0 0 16 16" aria-hidden="true" focusable="false">
      <path d={PATHS[name]} />
    </svg>
  );
}
