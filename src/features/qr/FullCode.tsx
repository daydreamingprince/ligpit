import { useEffect, useRef } from 'react';
import { CodePicture } from './CodePicture';
import type { QrStore } from './qrStore';
import type { QrBox } from './types';

export const FULL_PX = 1600;

interface Props {
  store: QrStore;
  sha256: string;
  crop?: QrBox;
  name: string;
  /** Another code under the same name is one arrow key away. */
  others: boolean;
  marks: string[];
  onClose: () => void;
}

/** White in both themes, with a white edge, so a phone can read it. Nothing moves and nothing covers the code. */
export function FullCode({ store, sha256, crop, name, others, marks, onClose }: Props) {
  const root = useRef<HTMLDivElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  useEffect(() => (close.current ?? root.current)?.focus(), []);
  return (
    <div className="qr-full" role="dialog" aria-modal="true" aria-label={name} tabIndex={-1} ref={root}>
      <button ref={close} type="button" className="qr-full-close" onClick={onClose}>
        Close <kbd>Esc</kbd>
      </button>
      <CodePicture store={store} sha256={sha256} crop={crop} maxPx={FULL_PX} sealed={false} edge />
      <p className="qr-full-name" dir="auto" data-long={name.length > 48}>
        {name}
      </p>
      {marks.length > 0 && <p className="qr-full-more">{marks.join(' · ')}</p>}
      {others && <p className="qr-full-more">← → shows the other one</p>}
    </div>
  );
}
