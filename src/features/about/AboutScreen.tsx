import { useEffect, useRef, type KeyboardEvent } from 'react';
import { version } from '../../../package.json';
import { AboutIcon } from './AboutIcon';
import { MESSAGE, SOURCE, SPONSOR } from './message';
import './about.css';

interface Props {
  onClose: () => void;
  /** The window may not open links yet, so each address is also on screen to copy. */
  onOpenLink: (url: string) => void;
}

export function AboutScreen({ onClose, onOpenLink }: Props) {
  const screen = useRef<HTMLDivElement>(null);
  const close = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    const before = document.activeElement;
    close.current?.focus();
    return () => {
      if (before instanceof HTMLElement) before.focus();
    };
  }, []);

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
    <div className="about" role="dialog" aria-modal="true" aria-labelledby="about-name" tabIndex={-1} ref={screen} onKeyDown={keys}>
      <button type="button" className="tb about-close" ref={close} onClick={onClose}>
        Close <kbd>Esc</kbd>
      </button>
      <div className="about-spread">
        <section className="about-facts">
          <AboutIcon />
          <h1 id="about-name">Ligpit</h1>
          <p className="mono about-version">Version {version}</p>
          <p>Free and open source, GPL-3.0-or-later</p>
          <p className="about-private">Your files stay on this computer. Ligpit never sends them anywhere.</p>
        </section>
        <section className="about-side">
          <div className="about-letter">
            <p>{MESSAGE}</p>
          </div>
          <div className="about-link">
            <button type="button" className="primary large" onClick={() => onOpenLink(SPONSOR)}>
              Support Ligpit
            </button>
            <span className="mono">{SPONSOR}</span>
          </div>
          <div className="about-link">
            <button type="button" className="secondary" onClick={() => onOpenLink(SOURCE)}>
              See the source
            </button>
            <span className="mono">{SOURCE}</span>
          </div>
        </section>
      </div>
    </div>
  );
}
