import { expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { tauriCore } from './core';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve(null)) }));

it('sends the CSV to the core as rows, under the names its command takes', async () => {
  const rows = [['Shop'], ['=1+1']];
  await tauriCore.saveCsv('Ligpit spending.csv', rows);
  expect(invoke).toHaveBeenCalledWith('money_save_csv', { suggestedName: 'Ligpit spending.csv', rows });
});
