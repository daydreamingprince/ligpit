import { useState, type FormEvent } from 'react';
import { qrErrorMessage } from './errors';
import { KIND_NAME, KINDS } from './model';
import type { QrStore } from './qrStore';
import type { QrRecord } from './types';

/** Kind and names, typed by the person. The picture itself is not changed. */
export function EditLabels({ store, record, onDone, onChanged }: { store: QrStore; record: QrRecord; onDone: () => void; onChanged?: (before: QrRecord) => void }) {
  const [kind, setKind] = useState(record.kind);
  const [person, setPerson] = useState(record.person_label ?? '');
  const [app, setApp] = useState(record.app_label ?? '');
  const [failed, setFailed] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const save = (event: FormEvent) => {
    event.preventDefault();
    if (busy) return;
    setFailed(null);
    setBusy(true);
    const changed = kind !== record.kind || person.trim() !== (record.person_label ?? '') || app.trim() !== (record.app_label ?? '');
    store.save(record.sha256, kind, person, app).then(
      () => {
        setBusy(false);
        if (changed) onChanged?.(record);
        onDone();
      },
      (error: unknown) => {
        setBusy(false);
        setFailed(qrErrorMessage(error, 'Ligpit couldn’t save that. Nothing was changed. Try again.'));
      },
    );
  };
  return (
    <form className="qr-edit" onSubmit={save}>
      <fieldset>
        <legend>Kind</legend>
        {KINDS.map((k) => (
          <button key={k} type="button" className={`qr-kind k-${k}`} aria-pressed={k === kind} disabled={busy} onClick={() => setKind(k)}>
            {KIND_NAME[k]}
          </button>
        ))}
      </fieldset>
      <label>
        Name
        <input dir="auto" value={person} maxLength={80} autoComplete="off" disabled={busy} onChange={(e) => setPerson(e.target.value)} />
      </label>
      <label>
        App
        <input dir="auto" value={app} maxLength={80} autoComplete="off" disabled={busy} onChange={(e) => setApp(e.target.value)} />
      </label>
      {failed && (
        <p className="qr-note" role="alert">
          {failed}
        </p>
      )}
      <div className="qr-acts">
        <button type="submit" className="primary" disabled={busy}>
          Save
        </button>
        <button type="button" className="secondary" disabled={busy} onClick={onDone}>
          Cancel
        </button>
      </div>
    </form>
  );
}
