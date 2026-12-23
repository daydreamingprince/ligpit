import './firstRun.css';

/** The rubber stamp from the desk: a honey wood handle, a brass collar and a red face. Only a picture. */
export function RubberStamp({ className }: { className: string }) {
  return (
    <svg className={`rubber ${className}`} viewBox="0 0 80 96" aria-hidden="true" focusable="false">
      <ellipse className="r-shadow" cx="40" cy="91" rx="36" ry="4" />
      <path className="r-wood" d="M40 3c11 0 18 8 18 18 0 8-6 12-8 18-1.6 5-1 12 3 18H27c4-6 4.6-13 3-18-2-6-8-10-8-18C22 11 29 3 40 3Z" />
      <path className="r-shine" d="M31 14c2-4 6-6 10-6-6 4-8 9-7 17-3-3-4-7-3-11Z" />
      <rect className="r-brass" x="24" y="55" width="32" height="8" rx="2" />
      <rect className="r-wood" x="8" y="62" width="64" height="18" rx="5" />
      <rect className="r-shine" x="12" y="65" width="56" height="3" rx="1.5" />
      <rect className="r-ink" x="11" y="80" width="58" height="8" rx="2" />
    </svg>
  );
}
