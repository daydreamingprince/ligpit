import type { AboutLink } from '../../lib/ipc';
import { AboutName } from '../about/AboutName';
import type { UpdateSource } from '../update/state';
import { KeysButton } from '../keys/KeysButton';
import { Icon } from './Icon';
import { isMac, shortcut } from './platform';
import { TextSizeButton } from './TextSizeButton';
import { PLACES, type Place } from './places';
import './places.css';

interface Props {
  /** First run and a missing folder show the wordmark only. */
  bare?: boolean;
  mute: boolean;
  onMute: () => void;
  onSearch: () => void;
  onAddFiles: () => void;
  /** Opens Phone Snap; there is no button without it. */
  onSnap?: (opener: HTMLElement) => void;
  onOpenLink?: (link: AboutLink) => void | Promise<void>;
  /** The real update source, when the app has one. */
  updates?: UpdateSource;
  /** Where the person is; nothing means the desk. */
  place?: Place | null;
  /** Goes to a place, or back to the desk from the one already open. */
  onPlace?: (place: Place) => void;
  /** Which places to show; the development page shows the hidden ones too. */
  places?: readonly (typeof PLACES)[number][];
  mac?: boolean;
}

export function TopBar({ bare, mute, onMute, onSearch, onAddFiles, onSnap, onOpenLink, updates, place, onPlace, places = PLACES, mac = isMac() }: Props) {
  return (
    <header className="top">
      {bare ? <span className="word">Ligpit</span> : <AboutName onOpenLink={onOpenLink} updates={updates} />}
      {bare ? (
        <>
          <span className="grow" />
          <TextSizeButton mac={mac} />
        </>
      ) : (
        <>
          <button type="button" className="tb" title="Search" aria-label="Search" onClick={onSearch}>
            <Icon name="search" />
            <span className="tb-word">Search</span> <kbd>{shortcut('K', mac)}</kbd>
          </button>
          <span className="grow" />
          {onPlace && (
            <nav className="places" aria-label="Places">
              {places.map(({ id, label, key, icon }) => (
                <button
                  key={id}
                  type="button"
                  className={`tb${id === 'codes' ? ' codes-entry' : ''}`}
                  data-place={id}
                  title={label}
                  // The key is told by aria-keyshortcuts, so the name is the place alone.
                  aria-label={label}
                  aria-current={place === id ? 'page' : undefined}
                  aria-keyshortcuts={key}
                  onClick={() => onPlace(id)}
                >
                  <Icon name={icon} />
                  <span className="tb-word">{label}</span> <kbd>{key}</kbd>
                </button>
              ))}
            </nav>
          )}
          {onSnap && (
            <button type="button" className="tb" title="Snap with phone" aria-label="Snap with phone" onClick={(event) => onSnap?.(event.currentTarget)}>
              <Icon name="phone" />
              <span className="tb-word">Snap with phone</span>
            </button>
          )}
          <button type="button" className="tb" title="Add files" aria-label="Add files" onClick={onAddFiles}>
            <Icon name="add" />
            <span className="tb-word">Add files</span> <kbd>{shortcut('O', mac)}</kbd>
          </button>
          <button
            type="button"
            className="tb"
            aria-label={mute ? 'Sound off' : 'Sound on'}
            onClick={onMute}
          >
            <Icon name={mute ? 'off' : 'on'} />
            <span className="wide">{mute ? 'Sound off' : 'Sound on'}</span> <kbd>M</kbd>
          </button>
          <TextSizeButton mac={mac} />
          <KeysButton mac={mac} />
        </>
      )}
    </header>
  );
}
