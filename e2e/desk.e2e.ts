import { expect, test } from '@playwright/test';
import {
  devCalls, devDrag, devFiled, openApp, pressKey, replaceText, SHELF_COUNTS, type InboxSetup,
} from './support';

test('first start asks where to keep files and choosing another folder opens the desk', async ({ page }) => {
  await openApp(page, {
    status: { state: 'noVault', vault: null },
    picked: '/made-up/Chosen Vault',
    folders: {
      '/made-up/Chosen Vault': { exists: true, hasFiles: true, syncKind: 'OneDrive' },
    },
  });

  await expect(page.getByRole('heading', { name: 'Where should Ligpit keep your files?' })).toBeVisible();
  await expect(page.locator('.sheet-card')).toContainText('Name, file and find your receipts, bills, warranties, IDs and other papers.');
  await expect(page.locator('.pathbox')).toHaveText('/made-up/Documents/Ligpit Vault');
  const start = page.getByRole('button', { name: 'Continue' });
  await expect(start).toBeEnabled();
  await expect(start).toBeFocused();

  await page.getByRole('button', { name: 'Choose another folder' }).click();
  await expect(page.locator('.pathbox')).toHaveText('/made-up/Chosen Vault');
  await expect(page.locator('.sheet-card')).toContainText('This folder already has files.');
  await expect(page.locator('.sheet-card')).toContainText('This folder syncs with OneDrive.');
  expect(await devCalls(page, 'vault_inspect')).toContainEqual({ path: '/made-up/Chosen Vault' });
  const use = page.getByRole('button', { name: 'Use this folder' });
  await expect(use).toBeEnabled();
  await expect(use).toBeFocused();

  await use.click();
  await expect(page.getByRole('heading', { name: 'Your desk is ready.' })).toBeVisible();
  await expect(page.getByRole('group', { name: 'Drawers' })).toBeVisible();
  await expect(page.locator('.win')).toBeFocused();
  expect(await devCalls(page, 'vault_choose')).toEqual([{ path: '/made-up/Chosen Vault' }]);
});

test('dropping one paper shows it and Enter files it into Receipts', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS });

  await expect(page.getByRole('heading', { name: 'Your desk is ready.' })).toBeVisible();
  await expect(page.locator('.win')).toBeFocused();

  await devDrag(page, 'enter', ['/made-up/receipt.jpg']);
  await expect(page.getByText('Drop to add to your desk')).toBeVisible();
  await expect(page.getByText('Your originals stay where they are.')).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(page.getByText('Drop to add to your desk')).toBeHidden();

  await devDrag(page, 'enter', ['/made-up/receipt.jpg']);
  await devDrag(page, 'drop', ['/made-up/receipt.jpg']);
  await expect(page.getByText('Drop to add to your desk')).toBeHidden();
  await expect(page.locator('.sentence')).toContainText('This is a receipt for the groceries from Fennel & Rye, bought 18 Dec 2026.');
  await expect(page.locator('[data-filename]')).toHaveText('2026-12-18_Fennel-and-Rye_groceries-receipt.jpg');
  await expect(page.locator('.sheet .page')).toHaveAttribute('data-drawn', 'true');
  await expect(page.locator('.win')).toBeFocused();
  expect(await devCalls(page, 'import_paths')).toEqual([{ paths: ['/made-up/receipt.jpg'] }]);

  await pressKey(page, 'Enter');
  await expect(page.getByRole('heading', { name: 'Your desk is clear.' })).toBeVisible();
  await expect(page.getByText('1 paper is exactly where you’d look for it.')).toBeVisible();
  await expect(page.locator('.slip.on')).toContainText('Filed in Receipts.');
  await expect(page.locator('[data-shelf="Receipts"] em')).toHaveText('32');
  await expect(page.locator('[data-shelf="Receipts"] .last')).toHaveText('Groceries receipt, Fennel and Rye');
  await expect(page.locator('.win')).toBeFocused();
  expect(await devFiled(page)).toEqual([{ id: 900, edits: { shelf: 'Receipts' } }]);
});

test('ten papers are filed once each when Enter is pressed fast', async ({ page }) => {
  const inbox: InboxSetup[] = Array.from({ length: 10 }, (_, i) => ({
    id: i + 1,
    key: 'warranty',
    overrides: { item: `tool ${i + 1}`, store: `Shop ${i + 1}`, date: `2026-01-${String(i + 1).padStart(2, '0')}`, shelf: 'Warranties' },
  }));
  await openApp(page, { shelves: [[0, null], [8, null], [0, null], [0, null], [0, null], [0, null]], inbox });

  await expect(page.locator('.sentence')).toContainText('tool 1');
  await expect(page.locator('.win')).toBeFocused();
  for (let i = 0; i < 10; i += 1) await pressKey(page, 'Enter');

  await expect(page.getByRole('heading', { name: 'Your desk is clear.' })).toBeVisible();
  await expect(page.getByText('10 papers are exactly where you’d look for them.')).toBeVisible();
  await expect(page.locator('[data-shelf="Warranties"] em')).toHaveText('18');
  await expect(page.locator('[aria-live]')).toContainText('Your desk is clear.');
  await expect(page.locator('.win')).toBeFocused();
  const filed = await devFiled(page);
  expect(filed.map((entry) => entry.id)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
  expect(filed.every((entry) => entry.edits.shelf === 'Warranties')).toBe(true);
});

test('each underlined word can be changed in place and Escape puts the old value back', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [
      { id: 1, key: 'warranty' },
      { id: 2, key: 'unknown', overrides: { shelf: undefined } },
    ],
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');

  const saved = page.locator('[data-filename]');
  await replaceText(page, page.getByRole('textbox', { name: 'Item' }), 'leaf blower', 'Enter');
  await expect(page.locator('.sentence')).toContainText('for the leaf blower');
  await expect(saved).toHaveText('2026-03-04_Harbourside_leaf-blower-warranty.pdf');
  await expect(page.locator('.win')).toBeFocused();

  await replaceText(page, page.getByRole('textbox', { name: 'Store or issuer' }), 'Harbour Tools', 'Enter');
  await expect(page.locator('.sentence')).toContainText('from Harbour Tools');
  await expect(saved).toHaveText('2026-03-04_Harbour-Tools_leaf-blower-warranty.pdf');
  await expect(page.locator('.win')).toBeFocused();

  const date = page.getByRole('textbox', { name: 'Date', exact: true });
  await date.click();
  await page.keyboard.press('ControlOrMeta+A');
  await page.keyboard.type('6 Mar 2026');
  await expect(saved).toHaveText('2026-03-06_Harbour-Tools_leaf-blower-warranty.pdf');
  await page.keyboard.press('Escape');
  await expect(page.locator('.sentence')).toContainText('bought 4 Mar 2026');
  await expect(saved).toHaveText('2026-03-04_Harbour-Tools_leaf-blower-warranty.pdf');
  await expect(page.locator('.win')).toBeFocused();

  await replaceText(page, page.getByRole('textbox', { name: 'Date', exact: true }), '5 Mar 2026', 'Enter');
  await expect(page.locator('.sentence')).toContainText('bought 5 Mar 2026');
  await expect(saved).toHaveText('2026-03-05_Harbour-Tools_leaf-blower-warranty.pdf');
  await expect(page.locator('.win')).toBeFocused();

  await replaceText(page, page.getByRole('textbox', { name: 'Date to remember' }), '5 Mar 2028', 'Enter');
  await expect(page.locator('.sentence')).toContainText('Cover ends on 5 Mar 2028.');
  await expect(page.locator('.win')).toBeFocused();
  expect(await devFiled(page)).toEqual([]);

  await pressKey(page, 'j');
  await expect(page.locator('.sentence')).toContainText('Call it');
  const name = page.getByRole('textbox', { name: 'Name' });
  await expect(name).toHaveAttribute('data-placeholder', 'give it a name');
  await replaceText(page, name, 'Garden note', 'Enter');
  await expect(page.locator('.sentence')).toContainText('Call it Garden note, dated 22 Dec 2026.');
  await expect(saved).toHaveText('2026-12-22_Garden-note.pdf');
  await expect(page.locator('.win')).toBeFocused();
  expect(await devFiled(page)).toEqual([]);
});

test('an unreadable date waits for a fix and Escape puts the old date back', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [
      { id: 1, key: 'warranty' },
      { id: 2, key: 'receipt' },
    ],
  });
  await expect(page.locator('.sentence')).toContainText('bought 4 Mar 2026.');

  const date = page.getByRole('textbox', { name: 'Date', exact: true });
  await replaceText(page, date, '31 Feb 2026', 'Enter');
  const bad = page.getByRole('textbox', { name: 'Date, please check' });
  await expect(bad).toHaveText('31 Feb 2026');
  await expect(page.locator('.note')).toContainText('Ligpit can’t read that date. Write it like 4 Mar 2026.');
  await expect(page.getByRole('button', { name: /File it/ })).toHaveAttribute('aria-disabled', 'true');
  await expect(page.locator('.hint')).toHaveText('Change the date, or press Esc to put the old one back.');
  await expect(page.locator('.win')).toBeFocused();

  await pressKey(page, 'Enter');
  await pressKey(page, 'Enter');
  expect(await devFiled(page)).toEqual([]);
  await expect(page.locator('.sentence')).toContainText('bought 31 Feb 2026');

  await pressKey(page, 'Escape');
  await expect(page.getByRole('textbox', { name: 'Date', exact: true })).toHaveText('4 Mar 2026');
  await expect(page.locator('.sentence')).toContainText('bought 4 Mar 2026.');
  await expect(page.getByRole('button', { name: /File it/ })).toHaveAttribute('aria-disabled', 'false');
  await expect(page.locator('.win')).toBeFocused();

  await pressKey(page, 'Enter');
  await expect(page.getByText('Filed in Warranties.')).toBeVisible();
  expect((await devFiled(page)).map((entry) => entry.id)).toEqual([1]);
});

test('the torn line on a small page with no picture stays clear of the file icon', async ({ page }) => {
  const inbox = Array.from({ length: 7 }, (_, i) => ({ id: i + 1, key: 'unreadable' }));
  await openApp(page, { inbox, failures: { get_page_image: 'internal' } });
  const mini = page.locator('.pile-list .mini').first();
  const icon = (await mini.locator('.page-caption .i').boundingBox())!;
  const tear = (await mini.locator('.tear path').boundingBox())!;
  expect(tear.y).toBeGreaterThanOrEqual(icon.y + icon.height);
});
