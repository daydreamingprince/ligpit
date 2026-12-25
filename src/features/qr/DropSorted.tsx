import { useEffect, useRef, useState } from 'react';
import { isMac, shortcut } from '../shell/platform';
import { CodePicture } from './CodePicture';
import { holdsSignIn, KIND_NAME, KINDS, rowTitle, shortTail } from './model';
import { qrErrorMessage } from './errors';
import { useQr, type QrStore } from './qrStore';
import type { QrRecord } from './types';

interface Props {
  store: QrStore;
  records: QrRecord[];
  papers?: number;
  notAdded?: number;
  duplicates?: number;
  undoTotal?: number;
  onDone: () => void;
  onName: (record: QrRecord) => void;
  onUndo: () => Promise<void>;
}

interface Held {
  record: QrRecord;
  why: string;
}

/** Where each screenshot of one drop went. Each is counted once, so the counts add up. */
export function DropSorted({ store, records, papers = 0, notAdded = 0, duplicates = 0, undoTotal, onDone, onName, onUndo }: Props) {
  const state = useQr(store);
  const root = useRef<HTMLDivElement>(null);
  const done = useRef<HTMLButtonElement>(null);
  const [unread, setUnread] = useState<Set<string> | null>(null);
  const [failed, setFailed] = useState<string | false>(false);
  const busy = useRef(false);

  useEffect(() => {
    let live = true;
    root.current?.focus();
    // Only a code of unknown kind can be one that was never read.
    const doubtful = records.filter((r) => r.kind === 'other');
    void Promise.all(doubtful.map((r) => store.open(r.sha256))).then((opened) => {
      if (!live) return;
      setUnread(new Set(doubtful.filter((_, i) => opened[i] === 'failed' || !(opened[i] as { codes: unknown[] }).codes.length).map((r) => r.sha256)));
    });
    return () => {
      live = false;
    };
  }, []);
  useEffect(() => done.current?.focus(), [!unread]);

  const held: Held[] = [];
  const sorted: QrRecord[] = [];
  for (const record of records) {
    if (unread?.has(record.sha256)) held.push({ record, why: 'Couldn’t be read. The picture is kept as it was.' });
    else if (record.kind === 'other') held.push({ record, why: 'Ligpit can’t tell what kind it is.' });
    else if (!record.person_label && !record.app_label) held.push({ record, why: 'Needs a name.' });
    else sorted.push(record);
  }
  const stacks = KINDS.map((kind) => ({ kind, these: sorted.filter((r) => r.kind === kind) })).filter((s) => s.these.length);
  const total = records.length;

  // Every held picture with a record that does not already say yes is opened
  // and covered until the full look answers, whatever the record says.
  const heldKey = held.map(({ record }) => record.sha256).join('|');
  useEffect(() => {
    if (!unread) return;
    for (const { record } of held) {
      if (record.kind === 'sign_in_code' || record.contains_sign_in_code === true) continue;
      if (state.opened[record.sha256] === undefined) void store.open(record.sha256);
    }
  }, [unread, heldKey]);

  const undo = () => {
    if (busy.current) return;
    busy.current = true;
    setFailed(false);
    onUndo().catch((error: unknown) => {
      busy.current = false;
      setFailed(qrErrorMessage(error, 'Ligpit couldn’t take all of them back. Nothing was deleted. Try Undo again.'));
    });
  };

  return (
    <div className="qr-drop" role="dialog" aria-modal="true" aria-labelledby="qr-drop-name" tabIndex={-1} ref={root}>
      <h1 id="qr-drop-name" role="status">
        {unread
          ? `${total} ${total === 1 ? 'screenshot' : 'screenshots'} sorted${held.length ? `, ${held.length} held out` : ''}${papers ? `, ${papers} ${papers === 1 ? 'paper' : 'papers'} added to your desk` : ''}${notAdded ? `, ${notAdded} not added` : ''}${duplicates ? `, ${duplicates} already in your folder` : ''}`
          : 'Sorting…'}
      </h1>
      {unread && (
        <>
          <ul className="qr-stacks" role="list" aria-label="Sorted by kind">
            {stacks.map(({ kind, these }, i) => (
              <li key={kind} className={`qr-slip qr-stack k-${kind}`} style={{ animationDelay: `${i * 45}ms` }}>
                <b>{these.length}</b>
                <strong>{KIND_NAME[kind]}</strong>
                {these.slice(0, 2).map((r) => (
                  <span key={r.sha256} dir="auto">
                    {rowTitle(r)}
                  </span>
                ))}
                {these.length > 2 && <span>and {these.length - 2} more</span>}
              </li>
            ))}
          </ul>
          {held.length > 0 && (
            <section className="qr-held" aria-labelledby="qr-held-name">
              <h2 id="qr-held-name">Held out for you: {held.length}</h2>
              <ul>
                {held.map(({ record, why }) => {
                  // The last digits tell one unnamed code from another.
                  const title = [rowTitle(record), record.person_label ? null : shortTail(record)].filter(Boolean).join(' ');
                  const opened = state.opened[record.sha256];
                  const sealed =
                    record.kind === 'sign_in_code' || record.contains_sign_in_code === true
                      ? true
                      : opened === undefined || opened === 'failed'
                        ? null
                        : holdsSignIn(record, opened);
                  return (
                  <li key={record.sha256}>
                    <CodePicture
                      store={store}
                      sha256={record.sha256}
                      maxPx={120}
                      lazy
                      sealed={sealed}
                    />
                    <span>
                      <strong dir="auto">{title}</strong>
                      {why}
                    </span>
                    <button
                      type="button"
                      className="secondary"
                      aria-label={`Name it: ${title}`}
                      onClick={() => onName(record)}
                    >
                      Name it
                    </button>
                  </li>
                  );
                })}
              </ul>
            </section>
          )}
        </>
      )}
      {failed && (
        <p className="qr-note" role="alert">
          {failed}
        </p>
      )}
      <div className="qr-acts">
        <button type="button" className="primary large" ref={done} onClick={onDone}>
          Done
        </button>
        <button type="button" className="secondary qr-undo" onClick={undo}>
          Undo all {undoTotal ?? total} <kbd>{shortcut('Z', isMac())}</kbd>
        </button>
      </div>
    </div>
  );
}
