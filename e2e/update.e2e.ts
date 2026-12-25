import { expect, test, type Page } from '@playwright/test';

async function scene(page: Page, name: string) {
  await page.goto(`/dev.html?scene=${name}`);
  await page.waitForFunction(() => Boolean(window.ligpitDev));
  await expect(page.locator('.win')).toBeVisible();
}

test('the update slip asks, says the paper truth and puts itself aside', async ({ page }) => {
  await scene(page, 'update-ask');
  await expect(page.getByRole('heading', { name: 'Check for new versions?' })).toBeVisible();
  await expect(page.locator('.upd')).toContainText('It sends nothing about your papers.');
  await expect(page.locator('.upd')).not.toContainText('Your papers never leave this computer.');
  await page.getByRole('button', { name: 'No thanks' }).click();
  await expect(page.locator('.upd')).toHaveCount(0);
});

test('a downloaded update can be put aside and See what’s new goes back to the Desk', async ({ page }) => {
  await scene(page, 'update-available');
  await expect(page.getByRole('heading', { name: /Ligpit 0\.3 is ready/ })).toBeVisible();
  await page.getByRole('button', { name: 'See what’s new' }).click();
  const news = page.getByRole('dialog', { name: 'What’s new' });
  await expect(news).toBeVisible();
  await expect(news.getByRole('button', { name: /Desk/ })).toBeFocused();
  await news.getByRole('button', { name: /Desk/ }).click();
  await expect(news).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Update' })).toBeVisible();
});

test('Stop returns a downloading slip to ready, and About shows the update words', async ({ page }) => {
  await scene(page, 'update-downloading');
  await expect(page.getByRole('heading', { name: /Getting Ligpit 0\.3/ })).toBeVisible();
  await page.getByRole('button', { name: 'Stop' }).click();
  await expect(page.getByRole('heading', { name: /Ligpit 0\.3 is ready/ })).toBeVisible();

  await scene(page, 'update-about-on');
  await expect(page.getByRole('switch', { name: 'Check for new versions' })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.upd-about')).toContainText('It sends nothing about your papers.');
  await expect(page.locator('.upd-about')).not.toContainText('leave this computer');
});
