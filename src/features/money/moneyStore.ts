import { useCallback, useEffect, useState } from 'react';
import { moneyDecideDouble, moneyList, moneySetCurrency, type MoneyData, type PossibleDouble } from '../../lib/ipc';

export const PROBLEM = 'Ligpit couldn’t read the amounts from your folder. Your files are safe.';
const NOT_SAVED = 'That answer couldn’t be saved. Try again.';

/** The amounts on filed papers, and the two answers the page can give the core. */
export function useMoney() {
  const [data, setData] = useState<MoneyData | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const load = useCallback(
    () =>
      moneyList().then(
        (found) => {
          setData(found);
          setProblem(null);
        },
        () => setProblem(PROBLEM),
      ),
    [],
  );
  useEffect(() => void load(), [load]);

  const answer = useCallback(
    (work: Promise<void>) => work.then(load, () => setProblem(NOT_SAVED)),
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
