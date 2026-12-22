import { expect, test } from '@playwright/test';
import {
  devDrag, openApp, pressKey, SHELF_COUNTS,
} from './support';

test('Escape from every layer returns focus to where it was', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [
      { id: 1, key: 'warranty' },
      { id: 2, key: 'receipt' },
    ],
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.locator('.win')).toBeFocused();

  const searchButton = page.getByRole('button', { name: /Search/ });
  await searchButton.focus();
  await pressKey(page, 'Enter');
  await expect(page.getByRole('dialog', { name: 'Search' })).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(searchButton).toBeFocused();

  const chip = page.locator('.say .chip');
  await chip.focus();
  await pressKey(page, 'Enter');
  await expect(page.getByRole('menu', { name: 'Choose a drawer' })).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(page.getByRole('menu')).toHaveCount(0);
  await expect(chip).toBeFocused();

  const sheet = page.locator('button.sheet');
  await sheet.focus();
  await pressKey(page, 'Enter');
  await expect(page.getByRole('dialog')).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(sheet).toBeFocused();

  const wordmark = page.getByRole('button', { name: 'About Ligpit' });
  await wordmark.focus();
  await pressKey(page, 'Enter');
  await expect(page.getByRole('dialog', { name: 'Ligpit' })).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(wordmark).toBeFocused();

  await wordmark.focus();
  await pressKey(page, 'Enter');
  const newsButton = page.getByRole('button', { name: 'What’s new' });
  await newsButton.click();
  await expect(page.getByRole('dialog', { name: 'What’s new' })).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(newsButton).toBeFocused();
  await pressKey(page, 'Escape');
  await expect(wordmark).toBeFocused();

  const drawerButton = page.locator('[data-shelf="Warranties"]');
  await drawerButton.focus();
  await expect(drawerButton).toBeFocused();
  await pressKey(page, 'Enter');
  await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
  const row = page.getByRole('listbox', { name: 'Papers in Warranties' }).getByRole('option').first();
  await expect(row).toBeFocused();
  await pressKey(page, 'Enter');
  await expect(page.getByRole('dialog')).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(row).toBeFocused();
  await pressKey(page, 'Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(drawerButton).toBeFocused();

  await devDrag(page, 'enter', ['/made-up/later.jpg']);
  await expect(page.getByText('Drop to add to your desk')).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(page.getByText('Drop to add to your desk')).toBeHidden();
  await expect(page.locator('.win')).toBeFocused();
});
