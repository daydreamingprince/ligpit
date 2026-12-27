// Development only: every state of the Phone Snap window, with a made-up code.
import { createPortal } from 'react-dom';
import { useEffect, useState } from 'react';
import { isMac } from '../shell/platform';
import { SnapDialog } from './SnapDialog';
import type { SnapStep, SnapView } from './types';

/** Looks like a QR code and cannot be scanned. */
export function sampleModules(): boolean[][] {
  const size = 33;
  const finder = (x: number, y: number) => {
    for (const [left, top] of [[0, 0], [size - 7, 0], [0, size - 7]]) {
      const dx = x - left!;
      const dy = y - top!;
      if (dx >= -1 && dx <= 7 && dy >= -1 && dy <= 7) {
        const ring = Math.max(Math.abs(dx - 3), Math.abs(dy - 3));
        return ring <= 3 && ring !== 2;
      }
    }
    return null;
  };
  let seed = 11;
  return Array.from({ length: size }, (_, y) =>
    Array.from({ length: size }, (_, x) => {
      seed = (seed * 48271) % 2147483647;
      return finder(x, y) ?? seed % 100 < 46;
    }),
  );
}

const photos = (n: number) => Array.from({ length: n }, (_, i) => ({ id: i + 1, name: `Photo ${i + 1}` }));
const view = (step: SnapStep, extra: Partial<SnapView> = {}): SnapView => ({ step, qr: sampleModules(), arrived: [], ...extra });

export const SNAP_VIEWS = {
  'snap-starting': ['starting', view('starting', { qr: null })],
  'snap-waiting': ['waiting for the phone', view('waiting')],
  'snap-connected': ['phone connected', view('connected')],
  'snap-receiving': ['a photo coming in', view('receiving', { progress: 0.6, arrived: photos(1) })],
  'snap-arrived': ['three arrived', view('connected', { arrived: photos(3) })],
  'snap-gone': ['the phone went away', view('gone', { arrived: photos(2) })],
  'snap-expired': ['code expired', view('expired')],
  'snap-no-network': ['no home network', view('noNetwork', { qr: null })],
  'snap-blocked': ['blocked', view('blocked', { qr: null })],
  'snap-too-large': ['photo too large', view('connected', { refused: 'tooLarge', arrived: photos(1) })],
  'snap-not-picture': ['not a picture', view('connected', { refused: 'notPicture' })],
} as const satisfies Record<string, readonly [string, SnapView]>;

/** Puts the window over the desk as the app would, with the desk behind out of reach. */
export function SnapScene({ start }: { start: SnapView }) {
  const [view, setView] = useState<SnapView | null>(start);
  const [host, setHost] = useState<Element | null>(null);
  useEffect(() => {
    const find = setInterval(() => {
      const win = document.querySelector('.win');
      if (win) setHost(win);
    }, 100);
    return () => clearInterval(find);
  }, []);
  useEffect(() => {
    if (!host || !view) return;
    const behind = [...host.children].filter((child) => !child.matches('.snap-scrim'));
    for (const child of behind) child.setAttribute('inert', '');
    return () => behind.forEach((child) => child.removeAttribute('inert'));
  }, [host, view]);
  if (!host || !view) return null;
  return createPortal(
    <SnapDialog
      view={view}
      mac={isMac()}
      onClose={() => setView(null)}
      onNewCode={() => setView({ ...view, step: 'waiting' })}
      onRetry={() => setView({ ...view, step: 'starting', qr: null })}
    />,
    host,
  );
}
