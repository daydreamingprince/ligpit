import { SHELVES } from '../../lib/ipc';
import './firstRun.css';

/** The six drawers in small. With `gap`, one is missing: only a picture. With `named`, a list of the folders. */
export function MiniDrawers({ gap, named }: { gap?: boolean; named?: boolean }) {
  if (named) {
    return (
      <ul className="mini-drawers named" role="list" aria-label="Folders for your papers">
        {SHELVES.map((shelf) => (
          <li key={shelf} className={`p-${shelf.toLowerCase()}`}>
            <span>{shelf}</span>
            <b aria-hidden="true" />
          </li>
        ))}
      </ul>
    );
  }
  return (
    <div className={gap ? 'mini-drawers gap' : 'mini-drawers'} aria-hidden="true">
      {SHELVES.map((shelf) => (
        <span key={shelf} className={`p-${shelf.toLowerCase()}`}>
          <i />
          <b />
        </span>
      ))}
    </div>
  );
}
