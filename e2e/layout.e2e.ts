import { expect, test } from '@playwright/test';
import { layoutIssues } from './layout';
import { devHold, devRelease, openApp, pressKey, SHELF_COUNTS, SHELVES } from './support';

const four = [
  { id: 1, key: 'warranty' },
  { id: 2, key: 'receipt' },
  { id: 3, key: 'bill' },
  { id: 4, key: 'medical' },
];

async function visitScreens(page: import('@playwright/test').Page, issues: string[]) {
  const collect = async (label: string) => {
    for (const issue of await layoutIssues(page)) issues.push(`${label}: ${issue}`);
  };
  await expect(page.locator('.sentence')).toContainText('warranty');
  await pressKey(page, '2');
  await expect(page.locator('.say .chip')).toHaveText('Warranties');
  await collect('desk');

  await page.locator('[data-shelf="Warranties"]').click();
  await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
  await expect(page.getByRole('listbox', { name: 'Papers in Warranties' }).getByRole('option').first()).toBeVisible();
  await collect('open drawer');
  await pressKey(page, 'Escape');
  await expect(page.locator('.win')).toBeVisible();

  const search = page.getByRole('button', { name: /Search/ });
  await search.focus();
  await pressKey(page, 'Enter');
  const field = page.getByRole('dialog', { name: 'Search' }).getByRole('combobox', { name: 'Search names and words' });
  await field.fill('records');
  await expect(page.getByRole('dialog', { name: 'Search' }).getByRole('listbox', { name: 'Results' }).getByRole('option').first()).toBeVisible();
  await collect('search');
  await pressKey(page, 'Escape');
  await expect(page.getByRole('dialog', { name: 'Search' })).toHaveCount(0);

  const sheet = page.locator('button.sheet');
  await sheet.focus();
  await pressKey(page, 'Enter');
  const preview = page.getByRole('dialog');
  await expect(preview).toBeVisible();
  await expect(preview.locator('.preview-turn .page')).toHaveAttribute('data-drawn', 'true');
  await preview.getByRole('button', { name: 'Show the text' }).click();
  await expect(preview.locator('.preview-text pre')).toContainText('Harbourside');
  await collect('preview and text');
  await pressKey(page, 'Escape');
  await expect(preview).toHaveCount(0);

  await page.getByRole('button', { name: 'About Ligpit' }).click();
  const about = page.getByRole('dialog', { name: 'Ligpit' });
  await expect(about).toBeVisible();
  await collect('about');
  await about.getByRole('button', { name: 'What’s new' }).click();
  const news = page.getByRole('dialog', { name: 'What’s new' });
  await expect(news).toBeVisible();
  await expect(news.getByRole('heading', { name: 'What’s new' })).toBeVisible();
  await collect('whats new');
  await pressKey(page, 'Escape');
  await pressKey(page, 'Escape');
  await expect(about).toHaveCount(0);
}

test('the smallest window has no sideways scroll and no text cut off', async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await openApp(page, { shelves: SHELF_COUNTS, inbox: four });
  const issues: string[] = [];
  await visitScreens(page, issues);
  expect(issues).toEqual([]);
});

test('200% text has no sideways scroll and no text cut off', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS, inbox: four });
  await page.evaluate(() => {
    document.documentElement.style.fontSize = '200%';
  });
  // Twice the smallest of its three sizes: the sentence steps down so that it still fits beside the page.
  await expect.poll(() => page.locator('.sentence').evaluate((el) => getComputedStyle(el).fontSize)).toBe('36px');
  await expect.poll(() => page.locator('body').evaluate((el) => getComputedStyle(el).fontSize)).toBe('28px');
  const issues: string[] = [];
  await visitScreens(page, issues);
  expect(issues).toEqual([]);
});

test('reduced motion removes flight and animation', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }] });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  expect(await page.evaluate(() => matchMedia('(prefers-reduced-motion: reduce)').matches)).toBe(true);
  const motion = await page.evaluate(() => {
    const sheet = getComputedStyle(document.querySelector('.sheet-wrap')!);
    const drawer = getComputedStyle(document.querySelector('.drawer')!);
    return {
      sheetAnimation: sheet.animationName,
      drawerAnimation: drawer.animationName,
      drawerTransition: drawer.transitionDuration,
    };
  });
  expect(motion.sheetAnimation).toBe('none');
  expect(motion.drawerAnimation).toBe('none');
  expect(motion.drawerTransition.split(',').every((part) => part.trim() === '0s')).toBe(true);

  await devHold(page, 'file_file');
  await pressKey(page, 'Enter');
  await expect(page.locator('[data-shelf="Warranties"].got')).toHaveCount(1);
  await devRelease(page, 'file_file');
  await expect(page.getByRole('heading', { name: 'Your desk is clear.' })).toBeVisible();
  await expect(page.locator('.slip.on')).toContainText('Filed in Warranties.');
  await expect(page.locator('.ghost')).toHaveCount(0);
  await expect(page.locator('[data-shelf="Warranties"].got')).toHaveCount(1);
  expect(await page.locator('[data-shelf="Warranties"]').evaluate((el) => getComputedStyle(el).animationName)).toBe('none');
  expect(await page.locator('[data-shelf="Warranties"] .card').evaluate((el) => getComputedStyle(el).boxShadow)).toContain('rgb(178, 76, 50)');
});

test('dark mode follows the system and keeps sheet paper bright', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'dark' });
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }] });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  expect(await page.evaluate(() => matchMedia('(prefers-color-scheme: dark)').matches)).toBe(true);
  expect(await page.evaluate(() => document.documentElement.dataset.theme ?? null)).toBeNull();
  const colors = await page.evaluate(() => {
    const css = (selector: string, property: string) => getComputedStyle(document.querySelector(selector)!).getPropertyValue(property);
    return {
      window: getComputedStyle(document.body).backgroundColor,
      ink: getComputedStyle(document.body).color,
      card: css('.drawer .card', 'background-color'),
      paper: css('.sheet .page', 'background-color'),
      focus: css('.say .chip', 'background-color'),
    };
  });
  expect(colors.window).toBe('rgb(23, 22, 20)');
  expect(colors.ink).toBe('rgb(239, 236, 230)');
  expect(colors.card).toBe('rgb(32, 30, 27)');
  expect(colors.paper).toBe('rgb(255, 253, 248)');

  await page.getByRole('button', { name: 'About Ligpit' }).click();
  const about = page.getByRole('dialog', { name: 'Ligpit' });
  await expect(about).toBeVisible();
  expect(await about.locator('.about-letter').evaluate((el) => getComputedStyle(el).backgroundColor)).toBe('rgb(255, 253, 248)');
  expect(await about.evaluate((el) => getComputedStyle(el).backgroundColor)).toBe('rgb(18, 17, 16)');
});

test('first run and the missing folder fit the smallest window and 200% text', async ({ page, context }) => {
  const issues: string[] = [];
  await page.setViewportSize({ width: 960, height: 640 });
  await openApp(page, { status: { state: 'noVault', vault: null } });
  await expect(page.getByRole('heading', { name: 'Where should Ligpit keep your files?' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Continue' })).toBeEnabled();
  for (const issue of await layoutIssues(page)) issues.push(`first run: ${issue}`);
  await page.evaluate(() => {
    document.documentElement.style.fontSize = '200%';
  });
  await expect.poll(() => page.locator('.pathbox').evaluate((el) => getComputedStyle(el).fontSize)).toBe('26px');
  for (const issue of await layoutIssues(page)) issues.push(`first run 200%: ${issue}`);

  const missing = await context.newPage();
  await missing.setViewportSize({ width: 960, height: 640 });
  await openApp(missing, { status: { state: 'missing', code: 'vaultMissing' } });
  await expect(missing.getByRole('heading', { name: 'Ligpit can’t find your folder.' })).toBeVisible();
  for (const issue of await layoutIssues(missing)) issues.push(`missing folder: ${issue}`);
  await missing.close();
  expect(issues).toEqual([]);
});

test('every shelf name fits and the drawer group is reachable at the smallest window', async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await openApp(page, {
    shelves: SHELVES.map((_, i) => [i + 1, `2026-11-0${i + 1}_A-very-long-invented-shop-name_${'a-very-long-invented-paper-name-'.repeat(3)}${i}.pdf`]) as [number, string | null][],
    inbox: [{ id: 1, key: 'warranty' }],
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  for (const shelf of SHELVES) {
    await expect(page.locator(`[data-shelf="${shelf}"]`)).toBeVisible();
    await expect(page.locator(`[data-shelf="${shelf}"] .label`)).toContainText(shelf);
  }
  expect(await layoutIssues(page)).toEqual([]);
  await page.locator('[data-shelf="Warranties"]').click();
  await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
  expect(await layoutIssues(page)).toEqual([]);
});
