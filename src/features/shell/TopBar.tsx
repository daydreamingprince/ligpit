import type { AboutLink } from '../../lib/ipc';
import { AboutName } from '../about/AboutName';
import { Icon } from './Icon';
import { isMac, shortcut } from './platform';

interface Props {
  /** First run and a missing folder show the wordmark only. */
  bare?: boolean;
  mute: boolean;
  onMute: () => void;
  onSearch: () => void;
  onAddFiles: () => void;
  onOpenLink?: (link: AboutLink) => void | Promise<void>;
  onComingUp?: () => void;
  mac?: boolean;
}

export function TopBar({ bare, mute, onMute, onSearch, onAddFiles, onOpenLink, onComingUp, mac = isMac() }: Props) {
  return (
    <header className="top">
      {bare ? <span className="word">Ligpit</span> : <AboutName onOpenLink={onOpenLink} />}
      {!bare && (
        <>
          <button type="button" className="tb" onClick={onSearch}>
            <Icon name="search" />
            Search <kbd>{shortcut('K', mac)}</kbd>
          </button>
          <span className="grow" />
          {onComingUp && (
            <button type="button" className="tb" onClick={onComingUp}>
              <svg className="i" viewBox="0 0 16 16" aria-hidden="true" focusable="false">
                <path d="M3 3.5h10V13H3zM3 6.5h10M5.5 2v3M10.5 2v3" />
              </svg>
              Coming Up
            </button>
          )}
          <button type="button" className="tb" onClick={onAddFiles}>
            <Icon name="add" />
            Add files <kbd>{shortcut('O', mac)}</kbd>
          </button>
          <button
            type="button"
            className="tb"
            aria-pressed={mute}
            aria-label={mute ? 'Sound off' : 'Sound on'}
            onClick={onMute}
          >
            <Icon name={mute ? 'off' : 'on'} />
            <span className="wide">{mute ? 'Sound off' : 'Sound on'}</span> <kbd>M</kbd>
          </button>
        </>
      )}
    </header>
  );
}
