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
  /** Opens the Money page, and closes it again. */
  onMoney?: () => void;
  moneyOpen?: boolean;
  onOpenLink?: (link: AboutLink) => void | Promise<void>;
  mac?: boolean;
}

export function TopBar({ bare, mute, onMute, onSearch, onAddFiles, onMoney, moneyOpen, onOpenLink, mac = isMac() }: Props) {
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
          {onMoney && (
            <button type="button" className="tb" data-money aria-pressed={moneyOpen} onClick={onMoney}>
              <svg className="i" viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M4 2l1.3 1L6.7 2 8 3l1.3-1 1.4 1L12 2v12l-1.3-1-1.4 1L8 13l-1.3 1-1.4-1L4 14zM6 6h4M6 9h4" /></svg>
              Money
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
