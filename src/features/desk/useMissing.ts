import { useCallback, useState } from 'react';

/** Remembers why each paper could not show a picture, keyed by file id. */
export function useMissing() {
  const [missing, setMissing] = useState<Record<number, string | null>>({});
  const remember = useCallback((id: number, code: string | null) => {
    setMissing((previous) => {
      if ((previous[id] ?? null) === code) return previous;
      const next = { ...previous };
      if (code) next[id] = code;
      else delete next[id];
      return next;
    });
  }, []);
  return { missing, remember };
}
