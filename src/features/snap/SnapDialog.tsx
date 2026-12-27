import { useEffect, useMemo, useRef, type KeyboardEvent, type ReactNode } from 'react';
import { WoodGrain } from '../desk/WoodGrain';
import type { Arrived, SnapView } from './types';
import { FIREWALL_LINE, PRIVATE_LINE, STEPS, TITLE, count, status } from './words';
import './snap.css';

interface Props {
  view: SnapView;
  mac: boolean;
  onClose: () => void;
  onNewCode: () => void;
  onRetry: () => void;
  /** Draws the small page of an arrived photo. Blank paper without it. */
  picture?: (paper: Arrived) => ReactNode;
}

function Code({ modules }: { modules: boolean[][] }) {
  const d = useMemo(
    () => modules.flatMap((row, y) => row.map((dark, x) => (dark ? `M${x} ${y}h1v1h-1z` : ''))).join(''),
    [modules],
  );
  const edge = 3;
  const size = modules.length + edge * 2;
  return (
    <svg className="snap-qr" viewBox={`${-edge} ${-edge} ${size} ${size}`} shapeRendering="crispEdges" aria-hidden="true">
      <rect x={-edge} y={-edge} width={size} height={size} fill="#fff" />
      <path d={d} fill="#000" />
    </svg>
  );
}

const Lines = () => (
  <span className="snap-lines" aria-hidden="true">
    <i /><i /><i /><i /><i />
  </span>
);

/** A phone and a computer with the line between them broken. */
const Broken = () => (
  <svg className="snap-broken" viewBox="0 0 220 90" aria-hidden="true">
    <rect x="14" y="10" width="38" height="70" rx="8" />
    <path d="M27 18h12" />
    <path className="way" d="M62 45h28M130 45h24" />
    <path className="cut" d="M102 33l16 24M118 33l-16 24" />
    <rect x="164" y="22" width="44" height="32" rx="4" />
    <path d="M154 66h64" />
  </svg>
);

/** The QR code, the steps and what has arrived, laid out on a board of the desk's wood. */
export function SnapDialog({ view, mac, onClose, onNewCode, onRetry, picture }: Props) {
  const box = useRef<HTMLDivElement>(null);
  const main = useRef<HTMLButtonElement>(null);
  const { step, arrived, qr } = view;
  const offline = step === 'noNetwork' || step === 'blocked' || step === 'failed';
  const action = step === 'expired' ? 'Make a new code' : offline ? 'Try again' : null;

  // The keyboard starts on the one thing to do, and stays there when the state changes it.
  useEffect(() => main.current?.focus(), [action]);

  const keys = (event: KeyboardEvent) => {
    // Nothing on the desk behind may answer to a key pressed here.
    event.stopPropagation();
    if (event.key === 'Escape') onClose();
    // With very large text the words scroll, and no control inside them takes the keyboard.
    const by = { ArrowDown: 60, ArrowUp: -60, PageDown: 240, PageUp: -240 }[event.key];
    if (by) box.current!.querySelector('.snap-scroll')!.scrollTop += by;
    if (event.key !== 'Tab') return;
    const all = [...box.current!.querySelectorAll<HTMLElement>('button')];
    const at = all.indexOf(document.activeElement as HTMLElement);
    const next = (at + (event.shiftKey ? -1 : 1) + all.length) % all.length;
    event.preventDefault();
    all[next]?.focus();
  };

  const said = status(view, mac);
  const trouble = offline || step === 'gone' || step === 'expired' || !!view.refused;

  return (
    // It can hold the keyboard itself, so a press on the board never hands keys to the desk.
    <div className="snap-scrim" tabIndex={-1} onKeyDown={keys}>
      <div ref={box} className="snap-board" role="dialog" aria-modal="true" aria-labelledby="snap-title">
        <WoodGrain seed={4} />
        <div className="snap-scroll" data-offline={offline || undefined}>
          {!offline && (
            <div className="snap-code" data-step={step}>
              <span className="snap-tape" aria-hidden="true" />
              {qr ? (
                <div role="img" aria-label={step === 'expired' ? 'QR code, expired' : 'QR code. Scan it with your phone camera.'}>
                  <Code modules={qr} />
                </div>
              ) : (
                <div className="snap-qr snap-making" aria-hidden="true" />
              )}
              {step === 'expired' && <span className="stamp p-warranties snap-mark" aria-hidden="true">Expired</span>}
              {(step === 'connected' || step === 'receiving') && <span className="stamp p-medical snap-mark" aria-hidden="true">Connected</span>}
            </div>
          )}
          <div className="snap-note">
            <h2 id="snap-title">{TITLE}</h2>
            {!offline && (
              <ol>
                {STEPS.map((text) => (
                  <li key={text}>{text}</li>
                ))}
              </ol>
            )}
            {offline ? (
              <Broken />
            ) : (
              <>
                <p className="snap-private">{PRIVATE_LINE}</p>
                <p className="snap-private">{FIREWALL_LINE}</p>
              </>
            )}
          </div>
          {arrived.length > 0 && (
            <ul className="snap-arrived" role="list" aria-label={`${count(arrived.length)} arrived`}>
              {arrived.map((paper) => (
                <li key={paper.id}>
                  <span className="snap-print">{picture ? picture(paper) : <Lines />}</span>
                  <span className="snap-name">{paper.name}</span>
                </li>
              ))}
            </ul>
          )}
        </div>
        <div className="snap-state" data-trouble={trouble || undefined}>
          <p role="status">{said}</p>
          {step === 'receiving' && (
            <progress role="progressbar" aria-label="Photo coming in" max={1} value={view.progress} />
          )}
        </div>
        <div className="snap-foot">
          {action && (
            <button ref={main} type="button" className="primary" onClick={step === 'expired' ? onNewCode : onRetry}>
              {action}
            </button>
          )}
          <button ref={action ? undefined : main} type="button" className="secondary" onClick={onClose}>
            Done <kbd>Esc</kbd>
          </button>
        </div>
      </div>
    </div>
  );
}
