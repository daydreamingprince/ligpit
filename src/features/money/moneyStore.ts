import { useCallback, useEffect, useRef, useState } from 'react';
import { moneyDecideDouble, moneyList, moneySetCurrency, type MoneyData, type PossibleDouble } from '../../lib/ipc';

export const PROBLEM = 'Ligpit couldn’t read the amounts from your folder. Your files are safe.';
const NOT_SAVED = 'That answer couldn’t be saved. Try again.';

/** The amounts on filed papers, and the two answers the page can give the core. */
export function useMoney() {
  const [data, setData] = useState<MoneyData | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  // Only the newest reading is shown: an older one can arrive after it.
  const turns = useRef(0);
  const newest = useRef<Promise<void>>(Promise.resolve());
  const load = useCallback(() => {
    const turn = ++turns.current;
    const reading: Promise<void> = moneyList().then(
      (found) => {
        if (turn !== turns.current) return newest.current;
        setData(found);
        setProblem(null);
      },
      () => {
        if (turn !== turns.current) return newest.current;
        setProblem(PROBLEM);
      },
    );
    newest.current = reading;
    return reading;
  }, []);
  useEffect(() => void load(), [load]);

  /** False if the answer could not be saved, so the page takes its own words back. */
  const answer = useCallback(
    (work: Promise<void>) => work.then(
      () => load().then(() => true),
      () => {
        setProblem(NOT_SAVED);
        return false;
      },
    ),
    [load],
  );
  return {
    data,
    problem,
    load,
    setCurrency: (id: number, currency: string | null) => answer(moneySetCurrency(id, currency)),
    decide: (double: PossibleDouble, decision: PossibleDouble['decision']) => answer(moneyDecideDouble(double.ids, decision)),
  };
}
