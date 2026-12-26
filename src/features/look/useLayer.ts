import { useEffect, useRef, type KeyboardEvent } from 'react';

/**
 * A layer over the desk: takes focus, keeps Tab inside, keeps keys from the desk,
 * and gives focus back to where the person was when it closes.
 */
export function useLayer(onKey: (event: KeyboardEvent) => void) {
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    const layer = root.current!;
    if (!layer.contains(before)) layer.focus();
    // WebKit says nothing when a button with the keyboard is removed, and keys would reach the desk.
    const watch = new MutationObserver(() => {
      if (layer.isConnected && document.activeElement === document.body) layer.focus();
    });
    watch.observe(layer, { childList: true, subtree: true });
    return () => {
      watch.disconnect();
      const usable = before?.isConnected && !before.matches(':disabled') && !before.closest('[inert]');
      (usable ? before : document.querySelector<HTMLElement>('.win'))?.focus();
    };
  }, []);

  const onKeyDown = (event: KeyboardEvent) => {
    // Search stays reachable from every layer.
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k') return;
    event.stopPropagation();
    if (event.key === 'Tab') {
      const stops = [...root.current!.querySelectorAll<HTMLElement>('button:not(:disabled), input, [tabindex="0"]')];
      const at = stops.indexOf(document.activeElement as HTMLElement);
      const next = at < 0 ? 0 : (at + (event.shiftKey ? -1 : 1) + stops.length) % stops.length;
      event.preventDefault();
      stops[next]?.focus();
      return;
    }
    onKey(event);
  };
  return { ref: root, onKeyDown, tabIndex: -1 };
}
