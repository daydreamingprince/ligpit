import { expect, test, type Page } from '@playwright/test';
import { auditPage, type AuditIssue } from './audit';
import { devCalls, openApp, pressKey, SHELF_COUNTS, type Setup } from './support';

/** openApp with the extra pretend codes asked for in the address (see src/dev/fakeQr.ts). */
async function openWith(page: Page, ask: string) {
  const setup: Setup = { shelves: SHELF_COUNTS, codes: true };
  await page.addInitScript((value) => {
    window.__LIGPIT_SETUP__ = value;
  }, setup);
  await page.goto(`/e2e/app.html?${ask}`);
  await page.waitForFunction(() => Boolean(window.ligpitDev));
  // The Q key works once the desk is up, which is when its button appears.
  await expect(page.getByRole('button', { name: /QR codes/ })).toBeVisible();
}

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

test('five keys from the desk to the full code, with 200 codes saved', async ({ page }) => {
  await openWith(page, 'qrmany=200');
  await page.evaluate(() => {
    const marks: Record<string, number> = {};
    (window as unknown as { qrMarks: typeof marks }).qrMarks = marks;
    window.addEventListener(
      'keydown',
      (event) => {
        if (event.key === 'q') marks.q ??= performance.now();
        if (event.key === 'Enter') marks.enter ??= performance.now();
      },
      true,
    );
    new MutationObserver((_, watch) => {
      if (!document.querySelector('.qr-full .qr-pic[data-drawn="true"]')) return;
      marks.shown = performance.now();
      watch.disconnect();
    }).observe(document.body, { subtree: true, childList: true, attributes: true });
  });
  // No pause between keys: none may be lost while the view is still opening.
  for (const key of ['q', 'c', 'o', 'r', 'Enter']) await page.keyboard.press(key);
  await expect(page.getByRole('dialog', { name: 'Corner Store Sample · Sample Pay' })).toBeVisible();
  await expect(page.locator('.qr-full .qr-pic[data-drawn="true"]')).toBeVisible();
  await expect(page.locator('.qr-find')).toHaveValue('cor');
  const marks = await page.evaluate(() => (window as unknown as { qrMarks: Record<string, number> }).qrMarks);
  const total = Math.round(marks.shown! - marks.q!);
  const afterEnter = Math.round(marks.shown! - marks.enter!);
  console.log(`QR timing, 200+ codes: Q to full code ${total} ms, Enter to full code ${afterEnter} ms`);
  expect(total).toBeLessThan(3000);
  // Rows far down the list have not had their pictures read.
  expect((await devCalls(page, 'qr_image')).length).toBeLessThan(60);
});

test('a drop is sorted by key, without motion when asked, and one key takes it back', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.setViewportSize({ width: 960, height: 640 });
  await openWith(page, 'qrdrop');
  await pressKey(page, 'q');
  const sorted = page.getByRole('dialog', { name: '11 screenshots sorted, 2 held out' });
  await expect(sorted).toBeVisible();
  await expect(sorted.getByRole('button', { name: 'Done' })).toBeFocused();
  await expect(sorted.locator('.qr-stack').first()).toHaveCSS('animation-name', 'none');
  expect(await auditPage(page)).toEqual([]);
  await pressKey(page, 'ControlOrMeta+z');
  await expect(page.locator('.qr-undone')).toHaveText('Undone. 11 screenshots were taken back.');
});

test('long names, other scripts and two people with one name fit the smallest window', async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await openWith(page, 'qrnames');
  await pressKey(page, 'q');
  const find = page.getByRole('searchbox');
  await expect(find).toBeFocused();
  await find.fill('maria cristina');
  await pressKey(page, 'Enter');
  const full = page.locator('.qr-full');
  await expect(full.locator('.qr-pic[data-drawn="true"]')).toBeVisible();
  for (const part of [full.locator('.qr-pic'), full.locator('.qr-full-name')]) {
    const box = (await part.boundingBox())!;
    expect(box.y + box.height).toBeLessThanOrEqual(640);
  }
  expect((await full.locator('.qr-pic').boundingBox())!.height).toBeGreaterThan(300);
  await pressKey(page, 'Escape');
  await find.fill('maria sample');
  await pressKey(page, 'Enter');
  await expect(page.getByRole('dialog', { name: '2 codes are named Maria Sample. Which one?' })).toBeVisible();
  await pressKey(page, '2');
  await expect(full.locator('.qr-full-name')).toHaveText('Maria Sample · Sample Pay · ··7746');
});
