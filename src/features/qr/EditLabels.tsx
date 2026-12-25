import { useState, type FormEvent } from 'react';
import { KIND_NAME, KINDS } from './model';
import type { QrStore } from './qrStore';
import type { QrRecord } from './types';

/** Kind and names, typed by the person. The picture itself is not changed. */
export function EditLabels({ store, record, onDone, onChanged }: { store: QrStore; record: QrRecord; onDone: () => void; onChanged?: (before: QrRecord) => void }) {
  const [kind, setKind] = useState(record.kind);
  const [person, setPerson] = useState(record.person_label ?? '');
  const [app, setApp] = useState(record.app_label ?? '');
  const [failed, setFailed] = useState(false);
  const save = (event: FormEvent) => {
    event.preventDefault();
    setFailed(false);
    const changed = kind !== record.kind || person.trim() !== (record.person_label ?? '') || app.trim() !== (record.app_label ?? '');
    store.save(record.sha256, kind, person, app).then(
      () => {
        if (changed) onChanged?.(record);
        onDone();
      },
      () => setFailed(true),
    );
  };
  return (
    <form className="qr-edit" onSubmit={save}>
      <fieldset>
        <legend>Kind</legend>
        {KINDS.map((k) => (
          <button key={k} type="button" className={`qr-kind k-${k}`} aria-pressed={k === kind} onClick={() => setKind(k)}>
            {KIND_NAME[k]}
          </button>
        ))}
      </fieldset>
      <label>
        Name
        <input dir="auto" value={person} maxLength={80} autoComplete="off" onChange={(e) => setPerson(e.target.value)} />
      </label>
      <label>
        App
        <input dir="auto" value={app} maxLength={80} autoComplete="off" onChange={(e) => setApp(e.target.value)} />
      </label>
      {failed && (
        <p className="qr-note" role="alert">
          Ligpit couldn’t save that. Nothing was changed. Try again.
        </p>
      )}
      <div className="qr-acts">
        <button type="submit" className="primary">
          Save
        </button>
        <button type="button" className="secondary" onClick={onDone}>
          Cancel
        </button>
      </div>
    </form>
  );
}
