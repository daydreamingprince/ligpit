import type { AboutLink } from '../../lib/ipc';
import { AboutName } from '../about/AboutName';
import { KeysButton } from '../keys/KeysButton';
import { Icon } from './Icon';
import { isMac, shortcut } from './platform';
import { TextSizeButton } from './TextSizeButton';

interface Props {
  /** First run and a missing folder show the wordmark only. */
  bare?: boolean;
  mute: boolean;
  onMute: () => void;
  onSearch: () => void;
  onAddFiles: () => void;
  onOpenLink?: (link: AboutLink) => void | Promise<void>;
  mac?: boolean;
}

export function TopBar({ bare, mute, onMute, onSearch, onAddFiles, onOpenLink, mac = isMac() }: Props) {
  return (
    <header className="top">
      {bare ? <span className="word">Ligpit</span> : <AboutName onOpenLink={onOpenLink} />}
      {bare ? (
        <>
          <span className="grow" />
          <TextSizeButton mac={mac} />
        </>
      ) : (
        <>
          <button type="button" className="tb" onClick={onSearch}>
            <Icon name="search" />
            Search <kbd>{shortcut('K', mac)}</kbd>
          </button>
          <span className="grow" />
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
          <TextSizeButton mac={mac} />
          <KeysButton mac={mac} />
        </>
      )}
    </header>
  );
}
