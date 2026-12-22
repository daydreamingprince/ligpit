import { expect, test } from '@playwright/test';
import {
  devCalls, devDrag, openApp, focusWindow, SHELF_COUNTS,
} from './support';

test('the folder going missing and coming back keeps the desk and the keyboard', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [
      { id: 1, key: 'warranty' },
      { id: 2, key: 'receipt' },
    ],
    picked: '/made-up/Other Vault',
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.getByRole('group', { name: 'Drawers' })).toBeVisible();

  await page.evaluate(() => window.ligpitDev!.setStatus({ state: 'missing', code: 'vaultMissing' }));
  await focusWindow(page);
  await expect(page.getByRole('heading', { name: 'Ligpit can’t find your folder.' })).toBeVisible();
  await expect(page.locator('.pathbox')).toHaveText('/made-up/Documents/Ligpit Vault');
  await expect(page.getByRole('group', { name: 'Drawers' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Try again' })).toBeFocused();

  await page.getByRole('button', { name: 'Try again' }).click();
  await expect(page.locator('[aria-live]')).toContainText('Ligpit still can’t find your folder.');
  await expect(page.getByRole('heading', { name: 'Ligpit can’t find your folder.' })).toBeVisible();

  await page.evaluate(() => window.ligpitDev!.setStatus({ state: 'ready', code: null }));
  await page.getByRole('button', { name: 'Try again' }).click();
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.getByRole('group', { name: 'Drawers' })).toBeVisible();
  await expect(page.locator('.win')).toBeFocused();

  await page.evaluate(() => window.ligpitDev!.setStatus({ state: 'missing', code: 'vaultMissing' }));
  await focusWindow(page);
  await expect(page.getByRole('heading', { name: 'Ligpit can’t find your folder.' })).toBeVisible();
  await page.evaluate(() => window.ligpitDev!.setStatus({ state: 'ready', code: null }));
  await focusWindow(page);
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.locator('.win')).toBeFocused();

  await page.evaluate(() => window.ligpitDev!.setStatus({ state: 'missing', code: 'vaultMissing' }));
  await focusWindow(page);
  await page.getByRole('button', { name: 'Choose folder' }).click();
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  expect(await devCalls(page, 'vault_use_existing')).toEqual([{ path: '/made-up/Other Vault' }]);
  await expect(page.locator('.win')).toBeFocused();
});

test('a refused file is named in one plain band and Dismiss closes it', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [{ id: 1, key: 'warranty' }],
    dropped: [{
      sourceName: 'notes.txt', status: 'notAdded', path: null, duplicateOf: null, id: null, code: 'unsupportedType', message: null,
    }],
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await devDrag(page, 'drop', ['/made-up/notes.txt']);
  const band = page.locator('.band');
  await expect(band).toContainText('notes.txt wasn’t added. Ligpit takes PDF, JPEG, PNG, WebP, TIFF and HEIC files.');
  await expect(band.getByRole('button', { name: 'Show names' })).toHaveCount(0);
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await band.getByRole('button', { name: 'Dismiss' }).click();
  await expect(band).toHaveCount(0);
  await expect(page.locator('.win')).toBeFocused();
});

test('several refused files can show their names once', async ({ page }) => {
  const refused = (sourceName: string) => ({
    sourceName, status: 'notAdded' as const, path: null, duplicateOf: null, id: null, code: 'unsupportedType', message: null,
  });
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [{ id: 1, key: 'warranty' }],
    dropped: [refused('notes.txt'), refused('recording.mp3')],
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await devDrag(page, 'drop', ['/made-up/notes.txt', '/made-up/recording.mp3']);
  const band = page.locator('.band');
  await expect(band).toContainText('2 files weren’t added. Ligpit takes PDF, JPEG, PNG, WebP, TIFF and HEIC files.');
  const show = band.getByRole('button', { name: 'Show names' });
  await expect(show).toHaveAttribute('aria-expanded', 'false');
  await show.click();
  await expect(show).toHaveAttribute('aria-expanded', 'true');
  await expect(band.locator('.names')).toHaveText('notes.txt, recording.mp3');
  await show.click();
  await expect(band.locator('.names')).toHaveCount(0);
  await band.getByRole('button', { name: 'Dismiss' }).click();
  await expect(band).toHaveCount(0);
});
