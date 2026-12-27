// The Money page on its own window, for the development page and its browser visits.
import { useCallback, useState } from 'react';
import { Preview } from '../features/look/Preview';
import type { MoneyCore } from '../features/moneypage/core';
import { MoneyBook } from '../features/moneypage/MoneyBook';

export function MoneyPageHost({ core }: { core: MoneyCore }) {
  const [look, setLook] = useState<number | null>(null);
  const [revision, setRevision] = useState(0);
  const [announcement, setAnnouncement] = useState({ id: 0, text: '' });
  const announce = useCallback((text: string) => setAnnouncement((old) => ({ id: old.id + 1, text })), []);
  const close = useCallback(() => {
    setLook(null);
    setRevision((n) => n + 1);
  }, []);
  return (
    <div className="win">
      <MoneyBook core={core} onLook={setLook} onBack={() => location.assign('dev.html')} onAnnounce={announce} covered={look !== null} revision={revision} />
      {look !== null && <Preview id={look} onClose={close} onNoFolder={close} />}
      <div className="sr" aria-live="polite">
        <span key={announcement.id}>{announcement.text}</span>
      </div>
    </div>
  );
}
