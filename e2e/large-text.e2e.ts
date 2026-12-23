import { expect, test, type Page } from '@playwright/test';
import { openApp, pressKey, SHELF_COUNTS } from './support';

const large = (page: Page) => page.evaluate(() => { document.documentElement.style.fontSize = '200%'; });

test.use({ viewport: { width: 960, height: 640 } });

test('a locked PDF in search shows only its icon at large text', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'locked' }] });
  await large(page);
  await pressKey(page, 'ControlOrMeta+k');
  await page.keyboard.type('state');
  const caption = page.locator('.hit-thumb .page-caption');
  await expect(caption).toBeVisible();
  await expect(caption).toHaveCSS('font-size', '0px');
  await expect(caption.locator('.i')).toBeVisible();
});

const fades = (page: Page, selector: string) => page.locator(selector).evaluate((el) => getComputedStyle(el).maskImage);

test('the desk sentence fades while there is more of it below, at large text', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }] });
  const box = page.locator('.say-scroll');
  await expect(box).not.toHaveAttribute('data-more');
  await large(page);
  await expect(box).toHaveAttribute('data-more', '');
  expect(await fades(page, '.say-scroll')).toContain('gradient');
  // The text can still grow for a moment on a busy computer, so go to the end again until it stays there.
  await expect(async () => {
    await box.evaluate((el) => { el.scrollTop = el.scrollHeight; });
    await expect(box).not.toHaveAttribute('data-more', { timeout: 500 });
  }).toPass({ timeout: 10_000 });
});

test('See all fades its cut row, and the last paper scrolls clear of the fade', async ({ page }) => {
  const inbox = Array.from({ length: 12 }, (_, i) => ({ id: i + 1, key: 'receipt' as const }));
  await openApp(page, { shelves: SHELF_COUNTS, inbox });
  await large(page);
  await page.getByRole('button', { name: /See all/ }).click();
  expect(await fades(page, '.grid')).toContain('gradient');
  await page.locator('.grid [tabindex="0"]').focus();
  await pressKey(page, 'End');
  const clear = await page.locator('.grid').evaluate((grid) => grid.getBoundingClientRect().bottom - grid.lastElementChild!.getBoundingClientRect().bottom);
  expect(clear).toBeGreaterThan(0);
});
