import { expect, test } from '@playwright/test';
import { auditPage, type AuditIssue } from './audit';
import { devCalls, openApp, pressKey, SHELF_COUNTS } from './support';

test('finds a code by name and fills the screen with it', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS, codes: true });
  await pressKey(page, 'q');
  const find = page.getByRole('searchbox', { name: 'Find a code by name, app or kind' });
  await expect(find).toBeFocused();
  await find.fill('corner');
  await pressKey(page, 'Enter');
  const full = page.getByRole('dialog', { name: 'Corner Store Sample · Sample Pay' });
  await expect(full.locator('.qr-pic[data-drawn="true"]')).toBeVisible();
  await expect(full).toHaveCSS('background-color', 'rgb(255, 255, 255)');
  const box = (await full.locator('.qr-pic').boundingBox())!;
  expect(box.width).toBeGreaterThan(400);
  expect(box.y + box.height).toBeLessThan(780);
  await pressKey(page, 'Escape');
  await expect(find).toBeFocused();
  await pressKey(page, 'Escape');
  await pressKey(page, 'Escape');
  // Opened by its key from the desk, so the keyboard goes back to the desk, as in every place.
  await expect(page.locator('.win')).toBeFocused();
  expect(await devCalls(page, 'file_file')).toEqual([]);
});

for (const scheme of ['light', 'dark'] as const) {
  test(`QR screens have names and readable contrast, ${scheme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    await page.setViewportSize({ width: 960, height: 640 });
    await openApp(page, { shelves: SHELF_COUNTS, codes: true });
    const issues: AuditIssue[] = [];
    const check = async (label: string) => {
      for (const issue of await auditPage(page)) issues.push({ ...issue, selector: `${label}: ${issue.selector}` });
    };
    await page.getByRole('button', { name: /QR codes/ }).click();
    const find = page.getByRole('searchbox');
    await expect(page.locator('.qr-sheet')).toBeVisible();
    await check('list');
    for (const name of ['parcel', 'sample mail', 'canteen', 'blurry', 'ferry']) {
      await find.fill(name);
      await expect(page.locator('.qr-say .sentence')).toBeVisible();
      await check(name);
    }
    await find.fill('tita');
    await pressKey(page, 'Enter');
    await expect(page.getByRole('dialog', { name: /Which one/ })).toBeVisible();
    await check('choose');
    await pressKey(page, '1');
    await expect(page.locator('.qr-full')).toBeVisible();
    await check('full');
    expect(issues).toEqual([]);
  });
}
