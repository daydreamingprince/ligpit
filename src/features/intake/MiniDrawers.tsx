import { SHELVES } from '../../lib/ipc';
import './firstRun.css';

/** The six drawers in small. With `gap`, one is missing. Only a picture. */
export function MiniDrawers({ gap }: { gap?: boolean }) {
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
