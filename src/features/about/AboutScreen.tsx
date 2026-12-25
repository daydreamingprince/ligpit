import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import { version } from '../../../package.json';
import { WhatsNew } from '../whatsnew/WhatsNew';
import { AboutIcon } from './AboutIcon';
import { AboutUpdates } from '../update/AboutUpdates';
import type { UpdateSource } from '../update/state';
import type { AboutLink } from '../../lib/ipc';
import { MESSAGE, SOURCE, SPONSOR } from './message';
import './about.css';

interface Props {
  onClose: () => void;
  /** Each address is also on screen to copy when the browser cannot be opened. */
  onOpenLink: (link: AboutLink) => void | Promise<void>;
  /** Only the development page has one so far. */
  updates?: UpdateSource;
}

export function AboutScreen({ onClose, onOpenLink, updates }: Props) {
  const screen = useRef<HTMLDivElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  const newsButton = useRef<HTMLButtonElement>(null);
  const newsWasOpen = useRef(false);
  const [failed, setFailed] = useState(false);

  const [news, setNews] = useState(false);

  useEffect(() => {
    if (newsWasOpen.current && !news) newsButton.current?.focus();
    newsWasOpen.current = news;
  }, [news]);

  useEffect(() => {
    const before = document.activeElement;
    close.current?.focus();
    return () => {
      if (before instanceof HTMLElement) before.focus();
    };
  }, []);

  const open = async (link: AboutLink) => {
    setFailed(false);
    try {
      await onOpenLink(link);
    } catch {
      setFailed(true);
    }
  };

  // Keys stay in here, so Enter or a number never files the paper behind this screen.
  const keys = (event: KeyboardEvent) => {
    event.stopPropagation();
    if (event.key === 'Escape') {
      event.preventDefault();
      onClose();
    } else if (event.key === 'Tab') {
      const stops = [...screen.current!.querySelectorAll('button')];
      const edge = event.shiftKey ? stops[0] : stops[stops.length - 1];
      if (document.activeElement === edge || document.activeElement === screen.current) {
        event.preventDefault();
        (event.shiftKey ? stops[stops.length - 1] : stops[0])!.focus();
      }
    }
  };

  return (
    <>
      <div className="about" role="dialog" aria-modal="true" aria-labelledby="about-name" tabIndex={-1} ref={screen} onKeyDown={keys} inert={news}>
        <button type="button" className="tb about-close" ref={close} onClick={onClose}>
          Close <kbd>Esc</kbd>
        </button>
        <div className="about-spread">
          <section className="about-facts">
            <AboutIcon />
            <h1 id="about-name">Ligpit</h1>
            <p className="mono about-version">Version {version}</p>
            <button type="button" className="secondary about-news" ref={newsButton} aria-haspopup="dialog" onClick={(event) => {
              event.currentTarget.focus(); // WebKit does not focus a clicked button, and going back returns here
              setNews(true);
            }}>
              What’s new
            </button>
            <p>Free and open source, GPL-3.0-or-later</p>
            <p className="about-private">Ligpit never sends your files anywhere. If your folder syncs to a cloud service, that service copies them.</p>
          </section>
          <section className="about-side">
            <div className="about-letter">
              <p>{MESSAGE}</p>
            </div>
            <div className="about-link">
              <button type="button" className="primary large" onClick={() => void open('support')}>
                Support Ligpit
              </button>
              <span className="mono">{SPONSOR}</span>
            </div>
            <div className="about-link">
              <button type="button" className="secondary" onClick={() => void open('source')}>
                See the source
              </button>
              <span className="mono">{SOURCE}</span>
            </div>
            {failed && (
              <p className="fine" role="alert">Couldn't open your browser. You can copy the address.</p>
            )}
            {updates && <AboutUpdates source={updates} />}
          </section>
        </div>
      </div>
      {news && createPortal(<WhatsNew onBack={() => setNews(false)} />, document.body)}
    </>
  );
}
