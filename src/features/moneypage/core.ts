/**
 * Everything the Money page asks of the core. The page calls nothing else.
 *
 * In 0.2 the core already has `money_set` and `money_undo`. It has no command for the rest:
 *
 * - `money_book() -> Book`
 *   Every filed paper that is money, INCLUDING the ones with no amount (`totalMinor: null`),
 *   with its drawer, plus the possible doubles and the computer's date. A paper marked
 *   "not a payment" may be left out. (`ipc.ts` names a `money_list`, but the core has none,
 *   and its shape has no drawer and no papers without an amount.)
 * - `money_decide_double(ids, decision: 'same' | 'different' | null)`
 *   Saved beside the papers, so a rebuild keeps the answer. `null` asks again.
 *   The core also finds the groups: same shop, amount and currency, close dates, or one reference.
 * - `money_save_csv(suggestedName, rows: string[][]) -> path | null`
 *   Opens the system Save dialog and writes the rows as CSV, with no cell that runs as a formula. `null` if the person cancels.
 * - `money_print()`
 *   Opens the system print dialog for this window. The page's print stylesheet prints only the shown receipt.
 * - `money_save_pdf(suggestedName, rows: SheetRow[]) -> path | null`
 *   is not built. The app's core leaves `savePdf` out, and the page then offers no Save PDF.
 */
import { invoke } from '@tauri-apps/api/core';
import { moneyDecideDouble, moneySet, moneyUndo, type MoneyDirection, type MoneyPaper, type MoneySetChanges, type PossibleDouble, type Shelf } from '../../lib/ipc';
import type { SheetRow } from './sheet';

export interface BookPaper extends Omit<MoneyPaper, 'totalMinor' | 'moneyDirection'> {
  /** Null when the saved record does not say whether it was paid or received. */
  moneyDirection: MoneyDirection | null;
  /** Whole smallest units as text, or null when the paper has no amount. */
  totalMinor: string | null;
  /** Decimal places of `totalMinor` as saved. Only a paper still to be checked can differ from its currency. */
  places?: number;
  drawer: Shelf | null;
}

/** A saved record that could not be used. With an id it is a paper in no total; without, an answer about doubles. */
export interface BookProblem {
  id: number | null;
  name: string;
  reason: 'damaged' | 'newer' | 'unread';
}

export interface Book {
  /** The computer's date, so the page opens on this month. */
  today: string;
  papers: BookPaper[];
  doubles: PossibleDouble[];
  problems: BookProblem[];
}

export interface MoneyCore {
  book(): Promise<Book>;
  set(id: number, changes: MoneySetChanges): Promise<unknown>;
  undo(id: number): Promise<unknown>;
  decide(ids: number[], decision: PossibleDouble['decision']): Promise<unknown>;
  saveCsv(suggestedName: string, rows: string[][]): Promise<string | null>;
  savePdf?(suggestedName: string, rows: SheetRow[]): Promise<string | null>;
  print?(): Promise<unknown>;
}

export const tauriCore: MoneyCore = {
  book: () => invoke<Book>('money_book'),
  set: moneySet,
  undo: moneyUndo,
  decide: moneyDecideDouble,
  saveCsv: (suggestedName, rows) => invoke<string | null>('money_save_csv', { suggestedName, rows }),
  print: () => invoke<void>('money_print'),
};
