import { expect, test } from '@playwright/test';
import {
  devCalls, modKey, openApp, pressKey, replaceText,
} from './support';

test('Undo takes back a filing, a move, a rename and a date change', async ({ page }) => {
  await openApp(page, {
    shelves: [[0, null], [0, null], [0, null], [0, null], [0, null], [0, null]],
    inbox: [
      { id: 1, key: 'warranty' },
      { id: 2, key: 'receipt' },
    ],
  });
  const mod = await modKey(page);

  await pressKey(page, 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Filed in Warranties.');
  const undoButton = page.locator('.slip.on').getByRole('button', { name: /Undo/ });
  await expect(undoButton).toBeVisible();
  await expect(page.locator('.win')).toBeFocused();
  await undoButton.click();
  await expect(page.locator('.slip.on')).toContainText('Put back on your desk.');
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.locator('[data-shelf="Warranties"] em')).toHaveText('0');
  await expect(page.locator('.win')).toBeFocused();
  expect(await devCalls(page, 'undo_filing')).toEqual([{ id: 1 }]);

  await pressKey(page, 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Filed in Warranties.');
  await page.locator('[data-shelf="Warranties"]').click();
  await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
  const row = page.getByRole('listbox', { name: 'Papers in Warranties' }).getByRole('option');
  await expect(row).toHaveCount(1);
  await expect(row).toBeFocused();
  await expect(page.locator('.filed-path')).toHaveText('Warranties/2026/2026-03-04_Harbourside_hedge-trimmer-warranty.pdf');

  await page.getByRole('button', { name: 'Drawer: Warranties. Move' }).click();
  await pressKey(page, '3');
  await expect(page.locator('.slip.on')).toContainText('Moved to Bills.');
  await expect(page.getByText('Nothing in Warranties yet.')).toBeVisible();
  expect(await devCalls(page, 'move_file')).toEqual([{ id: 1, shelf: 'Bills', date: null }]);
  await expect(page.locator('[data-shelf="Bills"] em')).toHaveText('1');
  await expect(page.locator('[data-shelf="Warranties"] em')).toHaveText('0');
  await pressKey(page, `${mod}+z`);
  await expect(page.locator('.slip.on')).toContainText('Moved back.');
  await expect(page.locator('[data-shelf="Bills"] em')).toHaveText('0');
  await expect(page.locator('[data-shelf="Warranties"] em')).toHaveText('1');
  expect(await devCalls(page, 'undo_filing')).toEqual([{ id: 1 }, { id: 1 }]);

  const back = page.getByRole('listbox', { name: 'Papers in Warranties' }).getByRole('option');
  await expect(back).toHaveCount(1);
  await expect(back).toContainText('Hedge trimmer warranty');

  const name = page.getByRole('textbox', { name: 'Name' });
  await replaceText(page, name, 'Hedge cutter cover', 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Renamed.');
  const renamed = await devCalls(page, 'rename_file');
  expect(renamed).toHaveLength(1);
  expect(renamed[0]!.id).toBe(1);
  expect(String(renamed[0]!.name)).toMatch(/^(\d{4}-\d{2}-\d{2}_)?Hedge cutter cover$/);
  await expect(name).toHaveText('Hedge cutter cover');
  await expect(back).toContainText('Hedge cutter cover');
  await pressKey(page, `${mod}+z`);
  await expect(page.locator('.slip.on')).toContainText('Name put back.');
  await expect(page.getByRole('textbox', { name: 'Name' })).toHaveText('Hedge trimmer warranty, Harbourside');
  await expect(back).toContainText('Hedge trimmer warranty');
  expect(await devCalls(page, 'undo_filing')).toEqual([{ id: 1 }, { id: 1 }, { id: 1 }]);

  const date = page.getByRole('textbox', { name: 'Date', exact: true });
  await replaceText(page, date, '5 Feb 2025', 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Date changed.');
  expect(await devCalls(page, 'move_file')).toEqual([
    { id: 1, shelf: 'Bills', date: null },
    { id: 1, shelf: 'Warranties', date: '2025-02-05' },
  ]);
  await expect(page.locator('.filed-path')).toContainText('Warranties/2025/');
  await expect(page.locator('.filed-path')).toContainText('2025-02-05');
  await pressKey(page, `${mod}+z`);
  await expect(page.locator('.slip.on')).toContainText('Date put back.');
  await expect(page.locator('.filed-path')).toHaveText('Warranties/2026/2026-03-04_Harbourside_hedge-trimmer-warranty.pdf');
  await expect(page.getByRole('textbox', { name: 'Date', exact: true })).toHaveText('4 Mar 2026');
  expect(await devCalls(page, 'undo_filing')).toEqual([{ id: 1 }, { id: 1 }, { id: 1 }, { id: 1 }]);

  await replaceText(page, page.getByRole('textbox', { name: 'Date', exact: true }), 'sometime', 'Enter');
  await expect(page.locator('.filed-no')).toContainText('Ligpit can’t read that date. Write it like 4 Mar 2026.');
  await expect(page.locator('.filed-no')).toContainText('Your file is unchanged.');
  await expect(page.locator('.filed-path')).toHaveText('Warranties/2026/2026-03-04_Harbourside_hedge-trimmer-warranty.pdf');
  expect(await devCalls(page, 'move_file')).toHaveLength(2);
});
