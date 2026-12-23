import { expect, test } from '@playwright/test';
import { auditPage } from './audit';

test('Money opens from the top bar, brings a paper out and goes back to the desk', async ({ page }) => {
  await page.goto('/dev.html?scene=money');
  const line = page.getByRole('button', { name: /^Kopi Alon, ₱?285\.00/ });
  await line.click();
  await expect(page.getByRole('button', { name: /^Look closer at Kopi Alon/ })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(line).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('group', { name: 'Drawers' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Money', exact: true })).toBeFocused();
});

for (const theme of ['light', 'dark']) {
  test(`Money fits the smallest window, ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 960, height: 640 });
    await page.goto(`/dev.html?scene=money&theme=${theme}`);
    await page.getByRole('button', { name: /^Total in Philippine Peso/ }).click();
    await expect(page.getByRole('region', { name: /papers behind this line/ })).toBeInViewport();
    const wide = await page.evaluate(() => [...document.querySelectorAll('.money, .money-scroll, .rc')].filter((el) => el.scrollWidth > el.clientWidth + 1).length);
    expect(wide).toBe(0);
  });
}

test('the Money page and the amount sentence have names and readable contrast', async ({ page }) => {
  for (const theme of ['light', 'dark']) {
    for (const scene of ['money', 'money-year', 'money-paper', 'amount-unknown', 'amount-doubt']) {
      await page.goto(`/dev.html?scene=${scene}&theme=${theme}`);
      await expect(page.locator(scene.startsWith('amount') ? '.sentence' : scene === 'money-year' ? '.year h2' : '.rc')).toBeVisible();
      if (scene === 'money-paper') await expect(page.locator('.behind-paper')).toBeVisible();
      expect(await auditPage(page), `${scene} ${theme}`).toEqual([]);
    }
  }
});
