import { useEffect, useLayoutEffect, useRef } from 'react';
import type { Slip as Message } from '../desk/deskStore';
import { shortcut } from './platform';

/** One dark message, in the ledge above the drawer it is about. It never takes focus. */
export function Slip({ slip, onDone, onUndo, live }: { slip: Message | null; onDone: () => void; onUndo: () => void; live?: boolean }) {
  const element = useRef<HTMLDivElement>(null);
  const shown = useRef<Message | null>(null);
  if (slip) shown.current = slip;
  const message = slip ?? shown.current;

  useLayoutEffect(() => {
    const el = element.current;
    if (!el || !slip) return;
    const host = el.parentElement!.getBoundingClientRect();
    const drawer = slip.shelf && el.parentElement!.querySelector(`[data-shelf="${slip.shelf}"]`);
    const width = el.offsetWidth;
    const rect = drawer ? drawer.getBoundingClientRect() : null;
    const centre = rect ? rect.left - host.left + rect.width / 2 : host.width / 2;
    const left = Math.max(12, Math.min(centre - width / 2, host.width - width - 12));
    el.style.left = `${left}px`;
    el.style.setProperty('--point', `${centre - left}px`);
    const cabinet = el.parentElement!.querySelector<HTMLElement>('.cabinet');
    el.style.bottom = `${(cabinet?.offsetHeight ?? 0) + 6}px`;
  }, [slip]);

  useEffect(() => {
    if (!slip) return;
    let timer: ReturnType<typeof setTimeout>;
    const hide = () => {
      if (element.current?.matches(':hover, :focus-within')) timer = setTimeout(hide, 2000);
      else onDone();
    };
    timer = setTimeout(hide, slip.ms);
    return () => clearTimeout(timer);
  }, [slip, onDone]);

  return (
    <div ref={element} className={`slip${slip ? ' on' : ''}${message?.shelf ? ' pointed' : ''}`} role={live ? 'status' : undefined} aria-live={live ? 'polite' : undefined}>
      {live ? <span key={message?.id}>{message?.message}</span> : message?.message}
      {slip?.undo && (
        <button type="button" className="slip-act" onClick={onUndo}>
          Undo <kbd>{shortcut('Z')}</kbd>
        </button>
      )}
    </div>
  );
}
