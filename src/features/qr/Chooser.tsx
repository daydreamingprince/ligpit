import { useEffect, useRef } from 'react';
import { CodePicture } from './CodePicture';
import { codeName, holdsSignIn, KIND_NAME, plainDetails, shortTail } from './model';
import { useQr } from './qrStore';
import type { QrStore } from './qrStore';
import type { QrRecord } from './types';

interface Props {
  store: QrStore;
  set: QrRecord[];
  onPick: (record: QrRecord) => void;
  onBack: () => void;
}

/** Two codes that look alike: the app name and the last digits are the largest things. */
export function Chooser({ store, set, onPick, onBack }: Props) {
  const state = useQr(store);
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => (root.current?.querySelector<HTMLElement>('.qr-card') ?? root.current)?.focus(), []);
  const who = set[0]!.person_label!;
  return (
    <div className="qr-pick" role="dialog" aria-modal="true" aria-labelledby="qr-pick-name" tabIndex={-1} ref={root}>
      <h1 id="qr-pick-name">
        {set.length} codes are named <bdi>{who}</bdi>. Which one?
      </h1>
      <div className="qr-pick-cards">
        {set.map((record, i) => (
          <button
            key={record.sha256}
            type="button"
            className={`qr-slip qr-card k-${record.kind} c${i % 3}`}
            aria-label={`${i + 1}: ${codeName(record)}${shortTail(record) ? `, ends ${shortTail(record)!.slice(2)}` : ''}`}
            onClick={() => onPick(record)}
          >
            <b className="qr-card-app">{record.app_label ?? KIND_NAME[record.kind]}</b>
            <b className="qr-card-tail">{shortTail(record) ?? ' '}</b>
            <span className="qr-card-more">{plainDetails(record).filter((detail) => !/number/.test(detail)).join(' · ')}</span>
            <CodePicture
              store={store}
              sha256={record.sha256}
              maxPx={480}
              sealed={holdsSignIn(record, state.opened[record.sha256])}
            />
            <kbd>{i + 1}</kbd>
          </button>
        ))}
      </div>
      <p className="qr-pick-how">
        Press a number. <kbd>Esc</kbd> goes back.
      </p>
      <button type="button" className="secondary" onClick={onBack}>
        Back
      </button>
    </div>
  );
}
