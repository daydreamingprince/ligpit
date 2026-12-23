// Removing a paper: the basket, Undo, and the answers that remove nothing.
import { expect, test, type Page } from '@playwright/test';
import { devCalls, devFail, modKey, openApp, pretend, type Setup } from './support';

const setup: Setup = { inbox: [{ id: 1, key: 'warranty' }, { id: 2, key: 'receipt' }] };

// Only the Mac's Trash is ready so far.
test.beforeEach(({ page }) => pretend(page, 'mac'));

async function removeCurrent(page: Page) {
  await page.locator('.stage [data-remove]').click();
  await page.locator('.remove-do').click();
}

test('the paper leaves by the basket, clear of the ledge, and Undo brings it back', async ({ page }) => {
  await openApp(page, setup);
  await removeCurrent(page);
  const basket = page.locator('.remove-near');
  await basket.waitFor();
  // At rest, wherever the slide has got to, its foot is above the ledge.
  const [foot, ledge] = await page.evaluate(() => [
    window.innerHeight - parseFloat(document.querySelector<HTMLElement>('.remove-near')!.style.bottom),
    document.querySelector('.ledge')!.getBoundingClientRect().top,
  ]);
  expect(foot).toBeLessThanOrEqual(ledge!);
  await expect(page.locator('.remove-ghost, .remove-basket')).toHaveCount(0);
  await expect(page.locator('[data-remove="1"]')).toHaveCount(0);

  await page.keyboard.press(`${await modKey(page)}+z`);
  await expect(page.locator('.stage [data-remove="1"]')).toBeVisible();
  await expect(page.locator('.remove-ghost, .remove-basket')).toHaveCount(0);
  await expect(page.locator('.stage .page').first()).toBeVisible();
});

test('an Undo that fails says so and shows no paper coming back', async ({ page }) => {
  await openApp(page, setup);
  await removeCurrent(page);
  await expect(page.locator('.slip')).toContainText('Trash');
  await devFail(page, 'restore_removed', 'undoUnavailable');
  await page.keyboard.press(`${await modKey(page)}+z`);
  await expect(page.locator('.slip')).toContainText('couldn’t put it back');
  await expect(page.locator('.remove-ghost, .remove-basket')).toHaveCount(0);
});

test('with reduced motion there is no basket, and the keyboard alone is enough', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await openApp(page, setup);
  await page.keyboard.press('r');
  await expect(page.getByRole('button', { name: 'Keep it' })).toBeFocused();
  await page.keyboard.press('Tab');
  await page.keyboard.press('Enter');
  await expect(page.locator('.slip')).toBeVisible();
  await expect(page.locator('.remove-ghost, .remove-basket')).toHaveCount(0);
  expect(await devCalls(page, 'remove_file')).toHaveLength(1);
});

test('on Windows nothing offers to remove a paper yet', async ({ page }) => {
  await pretend(page, 'windows');
  await openApp(page, setup);
  await expect(page.locator('.stage .page').first()).toBeVisible();
  await expect(page.locator('[data-remove]')).toHaveCount(0);
  await page.keyboard.press('r');
  await expect(page.locator('.remove-do')).toHaveCount(0);
  expect(await devCalls(page, 'remove_file')).toHaveLength(0);
});
