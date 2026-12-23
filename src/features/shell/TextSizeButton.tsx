import { useEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent } from 'react';
import { createPortal } from 'react-dom';
import { isMac } from './platform';
import { onTextSize, resetTextSize, STEPS, stepTextSize, textSize, textSizeUnsaved } from './textSize';
import './textSize.css';

interface CardProps {
  mac: boolean;
  size: number;
  onClose: (refocus: boolean) => void;
  opener: () => HTMLButtonElement | null;
}

function Card({ mac, size, onClose, opener }: CardProps) {
  const card = useRef<HTMLDivElement>(null);
  const command = mac ? '⌘' : 'Ctrl';
  const unsaved = useSyncExternalStore(onTextSize, textSizeUnsaved);
  useEffect(() => card.current?.focus(), []);
  useEffect(() => {
    const outside = (event: Event) => {
      if (!(event.target as Element).closest('.size-card, .size-open')) onClose(false);
    };
    window.addEventListener('pointerdown', outside, true);
    return () => window.removeEventListener('pointerdown', outside, true);
  }, [onClose]);

  const keys = (event: KeyboardEvent) => {
    // Cmd and Ctrl keys belong to the whole app. The rest stay here, away from the desk.
    if (event.metaKey || event.ctrlKey) return;
    event.stopPropagation();
    if (event.key === 'Escape') return onClose(true);
    if (event.key !== 'Tab') return;
    // The card is drawn at the end of the window, so Tab is told where it belongs: after its button.
    const stops = card.current!.querySelectorAll('button');
    const at = document.activeElement;
    if (event.shiftKey && (at === card.current || at === stops[0])) {
      event.preventDefault();
      opener()?.focus();
    } else if (!event.shiftKey && at === stops[stops.length - 1]) {
      // Not prevented: the browser carries on from the button to what follows it.
      opener()?.focus();
      onClose(false);
    }
  };

  return (
    <div
      ref={card}
      className="size-card"
      role="group"
      aria-label="Text size"
      tabIndex={-1}
      onKeyDown={keys}
      onBlur={(event) => {
        const next = event.relatedTarget as Element | null;
        if (next && !next.closest('.size-card, .size-open')) onClose(false);
      }}
    >
      <p className="size-title">Text size</p>
      <div className="size-row">
        <button type="button" className="secondary size-small" aria-label="Smaller text" aria-disabled={size === STEPS[0]} onClick={() => stepTextSize(-1)}>
          A<span aria-hidden="true">−</span>
        </button>
        <b className="mono">{size}%</b>
        <button type="button" className="secondary size-big" aria-label="Bigger text" aria-disabled={size === STEPS[STEPS.length - 1]} onClick={() => stepTextSize(1)}>
          A<span aria-hidden="true">+</span>
        </button>
      </div>
      <button type="button" className="filed-link size-reset" aria-disabled={size === 100} onClick={resetTextSize}>
        Back to 100%
      </button>
      {unsaved && <p className="size-unsaved">This size couldn’t be saved. It holds until you close Ligpit.</p>}
      <p className="size-keys">
        <kbd>{command} +</kbd> <kbd>{command} −</kbd> <kbd>{command} 0</kbd>
      </p>
    </div>
  );
}

/** The text size in the top bar: what it is now, and the card that changes it. */
export function TextSizeButton({ mac = isMac() }: { mac?: boolean }) {
  const size = useSyncExternalStore(onTextSize, textSize);
  const [open, setOpen] = useState(false);
  const before = useRef<HTMLElement | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const close = useRef((refocus: boolean) => {
    setOpen(false);
    if (!refocus) return;
    const back = before.current;
    (back?.isConnected && back !== document.body ? back : button.current)?.focus();
  }).current;

  return (
    <>
      <button
        ref={button}
        type="button"
        className="tb size-open"
        aria-label={`Text size, ${size}%`}
        aria-expanded={open}
        title="Text size"
        onKeyDown={(event) => {
          if (!open || event.key !== 'Tab' || event.shiftKey) return;
          event.preventDefault();
          document.querySelector<HTMLElement>('.size-card')?.focus();
        }}
        onClick={() => {
          if (open) return close(true);
          before.current = document.activeElement as HTMLElement | null;
          setOpen(true);
        }}
      >
        <span className="size-glyph" aria-hidden="true">
          <small>A</small>A
        </span>
        <span className="size-now mono">{size}%</span>
      </button>
      {open && createPortal(<Card mac={mac} size={size} onClose={close} opener={() => button.current} />, document.querySelector('.win') ?? document.body)}
    </>
  );
}
