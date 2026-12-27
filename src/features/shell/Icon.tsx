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
  calendar: 'M3 3.5h10v10H3zM3 6.5h10M5.5 2v3M10.5 2v3',
  receipt: 'M4 2l1.3 1L6.7 2 8 3l1.3-1 1.4 1L12 2v12l-1.3-1-1.4 1L8 13l-1.3 1-1.4-1L4 14zM6 6h4M6 9h4',
  qr: 'M2.5 2.5h4v4h-4zM9.5 2.5h4v4h-4zM2.5 9.5h4v4h-4zM9.5 9.5h1.5M13.5 9.5v4h-4v-1.5',
  phone: 'M5 2h6v12H5zM7.5 12h1',
} as const;

export function Icon({ name }: { name: keyof typeof PATHS }) {
  return (
    <svg className="i" viewBox="0 0 16 16" aria-hidden="true" focusable="false">
      <path d={PATHS[name]} />
    </svg>
  );
}
