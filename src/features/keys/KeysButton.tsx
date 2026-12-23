import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { canRemove } from '../remove/ready';
import { isMac } from '../shell/platform';
import { cap, GROUPS, PLACES, placeNow, type Place } from './keys';
import './keys.css';

const typing = (target: EventTarget | null) =>
  target instanceof HTMLElement && (target.isContentEditable || target.matches('input, textarea, select, [contenteditable]'));

function Card({ place, mac, onClose }: { place: Place; mac: boolean; onClose: () => void }) {
  const card = useRef<HTMLDivElement>(null);
  useEffect(() => card.current?.focus(), []);
  const { title, groups } = PLACES[place];
  return (
    <div className="keys-back" onMouseDown={(event) => {
      event.preventDefault();
      if (event.target === event.currentTarget) onClose();
    }}>
      <div ref={card} className="keys-card" role="dialog" aria-modal="true" aria-labelledby="keys-title" tabIndex={-1}>
        <header>
          <h1 id="keys-title">{title}</h1>
          <button type="button" className="tb" onClick={onClose}>Close <kbd>Esc</kbd></button>
        </header>
        <div className="keys-list" tabIndex={0} role="region" aria-label="All keys">
          {groups.filter((name) => name !== 'remove' || canRemove()).map((name) => (
            <section key={name}>
              <h2>{GROUPS[name].title}</h2>
              <dl>
                {GROUPS[name].rows.map((row) => (
                  <div key={row.words}>
                    <dt>{row.words}</dt>
                    <dd>
                      {row.codes.map((code) => (
                        <span key={code}>
                          <kbd aria-hidden="true">{cap(code, mac)[0]}</kbd>
                          <span className="sr">{cap(code, mac)[1]} </span>
                        </span>
                      ))}
                    </dd>
                  </div>
                ))}
              </dl>
            </section>
          ))}
        </div>
      </div>
    </div>
  );
}

/** The "?" at the end of the top bar, and the card it opens. */
export function KeysButton({ mac = isMac() }: { mac?: boolean }) {
  const [place, setPlace] = useState<Place | null>(null);
  const before = useRef<HTMLElement | null>(null);
  const button = useRef<HTMLButtonElement>(null);

  const open = () => {
    const found = placeNow();
    if (!found) return;
    before.current = document.activeElement as HTMLElement | null;
    setPlace(found);
  };
  const close = () => {
    setPlace(null);
    const back = before.current;
    (back?.isConnected && back !== document.body ? back : button.current)?.focus();
  };

  // Heard before anything else on the page, so no layer or paper acts on a key meant for the card.
  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      if (!place) {
        if (event.key !== '?' || event.metaKey || event.ctrlKey || event.altKey || typing(event.target)) return;
        event.preventDefault();
        event.stopImmediatePropagation();
        if (!event.repeat) open();
        return;
      }
      event.stopImmediatePropagation();
      if (event.key === 'Escape' || event.key === '?') {
        event.preventDefault();
        if (!event.repeat) close();
      } else if (event.key === 'Tab') {
        event.preventDefault();
        const stops = [...document.querySelectorAll<HTMLElement>('.keys-card button, .keys-list')];
        const at = stops.indexOf(document.activeElement as HTMLElement);
        stops[(at + (event.shiftKey ? -1 : 1) + stops.length) % stops.length]?.focus();
      }
    };
    window.addEventListener('keydown', keys, true);
    return () => window.removeEventListener('keydown', keys, true);
  });

  return (
    <>
      <button ref={button} type="button" className="tb keys-open" data-keep-focus aria-label="Keys" aria-haspopup="dialog" title="Keys (?)" onClick={open}>
        <kbd aria-hidden="true">?</kbd>
      </button>
      {place && createPortal(<Card place={place} mac={mac} onClose={close} />, document.querySelector('.win') ?? document.body)}
    </>
  );
}
