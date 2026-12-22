import { expect, test } from '@playwright/test';
import { openApp, pressKey, replaceText } from './support';

const emptyShelves: [number, string | null][] = [[0, null], [0, null], [0, null], [0, null], [0, null], [0, null]];
const twoPapers = [
  { id: 1, key: 'warranty' },
  { id: 2, key: 'receipt' },
];

test('with reduced motion the drawer mark ends when the filing is undone', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await openApp(page, { shelves: emptyShelves, inbox: twoPapers });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await pressKey(page, 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Filed in Warranties.');
  await expect(page.locator('[data-shelf="Warranties"].got')).toHaveCount(1);
  await page.locator('.slip.on').getByRole('button', { name: /Undo/ }).click();
  await expect(page.locator('.slip.on')).toContainText('Put back on your desk.');
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.locator('.drawer.got')).toHaveCount(0);
});

test('with reduced motion the drawer mark ends when the Filed in slip is replaced', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await openApp(page, { shelves: emptyShelves, inbox: twoPapers });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await pressKey(page, 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Filed in Warranties.');
  await expect(page.locator('[data-shelf="Warranties"].got')).toHaveCount(1);
  await page.locator('[data-shelf="Warranties"]').click();
  await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
  const name = page.getByRole('textbox', { name: 'Name' });
  await replaceText(page, name, 'Hedge cutter cover', 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Renamed.');
  await expect(page.locator('.drawer.got')).toHaveCount(0);
});

test('with reduced motion only the drawer just filed into is marked', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await openApp(page, { shelves: emptyShelves, inbox: twoPapers });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await pressKey(page, 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Filed in Warranties.');
  await expect(page.locator('.drawer.got')).toHaveCount(1);
  await expect(page.locator('[data-shelf="Warranties"].got')).toHaveCount(1);
  await pressKey(page, 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Filed in Receipts.');
  await expect(page.locator('.drawer.got')).toHaveCount(1);
  await expect(page.locator('[data-shelf="Receipts"].got')).toHaveCount(1);
  await expect(page.locator('[data-shelf="Warranties"].got')).toHaveCount(0);
});
