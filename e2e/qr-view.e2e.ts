import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import { auditPage } from './audit';
import { layoutIssues } from './layout';

async function scene(page: Page, name: string, more = '') {
  await page.goto(`/dev.html?scene=${name}${more}`);
  await page.waitForFunction(() => Boolean(window.ligpitDev));
  await expect(page.locator('.win')).toBeVisible();
}

async function tabTo(page: Page, selector: string, tabKey = 'Tab', limit = 30) {
  for (let i = 0; i < limit; i += 1) {
    if (await page.evaluate((want) => document.activeElement?.matches(want) ?? false, selector)) return;
    await page.keyboard.press(tabKey);
  }
  throw new Error(`Tab did not reach ${selector}`);
}

test('the QR screen opens from the top bar and Q, with the keys card row', async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await scene(page, 'four');
  await expect(page.getByRole('button', { name: 'QR codes' })).toBeVisible();
  await page.keyboard.press('q');
  await expect(page.getByRole('heading', { level: 1, name: 'QR codes' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.win')).toBeFocused();
  await page.keyboard.press('?');
  const keys = page.getByRole('dialog', { name: 'Keys on the desk' });
  await expect(keys).toContainText('QR codes');
  await expect(keys).not.toContainText('Money');
});

test('opening 1,000 code pictures fetches only what is on screen', async ({ page }) => {
  await page.emulateMedia({ colorScheme: 'light', reducedMotion: 'reduce' });
  await page.setViewportSize({ width: 960, height: 640 });
  const started = Date.now();
  await scene(page, 'qr-many');
  await expect(page.locator('.qr-count')).toHaveText('1,000 codes');
  const openMs = Date.now() - started;
  await page.waitForTimeout(400);
  const images = await page.evaluate(() => window.ligpitDev!.calls.filter((call) => call.cmd === 'qr_image').length);
  const opens = await page.evaluate(() => window.ligpitDev!.calls.filter((call) => call.cmd === 'qr_open').length);
  console.log(`QR timing, 1,000 codes: view ready ${openMs} ms, qr_image ${images}, qr_open ${opens}`);
  expect(images).toBeLessThan(80);
  expect(opens).toBeLessThan(80);
  expect(openMs).toBeLessThan(5000);
});

test('This is not a code works by keyboard with Undo and keeps the keyboard in the screen', async ({ page }, testInfo) => {
  const tabKey = testInfo.project.name.includes('webkit') ? 'Alt+Tab' : 'Tab';
  await scene(page, 'qr');
  const find = page.getByRole('searchbox', { name: 'Find a code by name, app or kind' });
  await expect(find).toBeFocused();
  await find.fill('school');
  await page.keyboard.press('ArrowDown');
  await expect(page.locator('.qr-row[aria-current="true"]')).toBeFocused();
  await tabTo(page, '.qr-not-code', tabKey);
  await page.keyboard.press('Enter');
  await expect(page.locator('.qr-row[aria-current="true"]')).toBeVisible();
  await expect(page.getByText('Moved to Inbox. It is no longer in QR codes.')).toBeVisible();
  await expect(page.locator('.qr-find')).not.toBeFocused();
  await page.keyboard.press('ControlOrMeta+z');
  await expect(page.locator('.qr-row[aria-current="true"]')).toContainText('Sample School');
  await expect(page.locator('.qr-row[aria-current="true"]')).toBeFocused();
});

test('Put it in QR codes works from the desk by keyboard, with Undo and no picture reread', async ({ page }, testInfo) => {
  const tabKey = testInfo.project.name.includes('webkit') ? 'Alt+Tab' : 'Tab';
  await scene(page, 'desk-has-code');
  await expect(page.getByRole('button', { name: 'Put it in QR codes' })).toBeVisible();
  await tabTo(page, '[data-keep-qr]', tabKey);
  await page.keyboard.press('Enter');
  await expect(page.getByText('Moved to QR codes.', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Put it in QR codes' })).toHaveCount(0);
  await expect(page.locator('.win')).toBeFocused();
  const calls = await page.evaluate(() => ({
    keep: window.ligpitDev!.calls.filter((call) => call.cmd === 'qr_keep').length,
    open: window.ligpitDev!.calls.filter((call) => call.cmd === 'qr_open').length,
    image: window.ligpitDev!.calls.filter((call) => call.cmd === 'qr_image').length,
  }));
  expect(calls).toEqual({ keep: 1, open: 0, image: 0 });
  await page.keyboard.press('ControlOrMeta+z');
  await expect(page.getByRole('button', { name: 'Put it in QR codes' })).toBeVisible();
});

test('a found code picture opens in QR codes from search, not a drawer or preview', async ({ page }) => {
  await scene(page, 'qr');
  await page.keyboard.press('ControlOrMeta+k');
  const search = page.getByRole('combobox', { name: 'Search names and words' });
  await search.fill('school');
  await expect(page.getByRole('option').first()).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('heading', { level: 1, name: 'QR codes' })).toBeVisible();
  await expect(page.locator('.preview, .shelfview')).toHaveCount(0);
  await expect(page.locator('.qr-row[aria-current="true"]')).toContainText('Sample School');
  await expect(page.locator('.qr-say')).toContainText('This is a link from Sample School.');
});

test('a mixed drop says both what was sorted and what went to the desk, and Undo all takes both back', async ({ page }) => {
  await page.goto('/dev.html?scene=qr-dropped');
  await page.waitForFunction(() => Boolean(window.ligpitDev));
  const sorted = page.getByRole('dialog', { name: /3 screenshots sorted, 1 paper added to your desk/ });
  await expect(sorted).toBeVisible();
  await expect(page.getByRole('button', { name: /Undo all 4/ })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Done' })).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(page.getByRole('button', { name: /Undo all 4/ })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect.poll(async () => page.evaluate(() => window.ligpitDev!.calls.filter((call) => call.cmd === 'undo_import').map((call) => call.args))).toEqual([{ ids: [910001, 910002, 910003, 7] }]);
  await expect(page.getByText('Undone. 3 screenshots and 1 paper were taken back.').first()).toBeVisible();
});

test('every QR scene and the desk code scene hold at 200% text in the smallest window', async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await page.emulateMedia({ reducedMotion: 'reduce' });
  for (const name of ['qr', 'qr-empty', 'qr-many', 'qr-sealed', 'qr-link', 'desk-has-code']) {
    await scene(page, name);
    await page.evaluate(() => (document.documentElement.style.fontSize = '200%'));
    await page.waitForTimeout(150);
    expect(await layoutIssues(page), name).toEqual([]);
    expect(await auditPage(page), name).toEqual([]);
  }
});

test('sealed and link screens hold at 200% text in the smallest window, keyboard only', async ({ page }, testInfo) => {
  const tabKey = testInfo.project.name.includes('webkit') ? 'Alt+Tab' : 'Tab';
  await page.setViewportSize({ width: 960, height: 640 });
  await page.emulateMedia({ reducedMotion: 'reduce' });
  for (const name of ['qr-sealed', 'qr-link']) {
    await scene(page, name);
    await page.evaluate(() => (document.documentElement.style.fontSize = '200%'));
    await expect(page.locator('.qr-sheet')).toBeVisible();
    expect(await layoutIssues(page), name).toEqual([]);
    expect(await auditPage(page), name).toEqual([]);
  }
  await scene(page, 'qr-link');
  await page.evaluate(() => (document.documentElement.style.fontSize = '200%'));
  const find = page.getByRole('searchbox', { name: 'Find a code by name, app or kind' });
  await find.fill('parcel');
  await page.keyboard.press('ArrowDown');
  await expect(page.locator('.qr-url')).toHaveCount(0);
  await expect(page.locator('.qr-say')).toContainText('The words before the @ are not the site');
  await expect(page.locator('.qr-say')).toContainText('This address is not encrypted');
  let reached = false;
  for (let i = 0; i < 20 && !reached; i += 1) {
    await page.keyboard.press(tabKey);
    reached = await page.evaluate(() => document.activeElement?.textContent?.trim() === 'Show the full address');
  }
  expect(reached).toBe(true);
  await page.keyboard.press('Enter');
  await expect(page.locator('.qr-url')).toContainText('http://courier.example@parcel.invalid/track/sample');
  expect(await layoutIssues(page), 'link shown').toEqual([]);
});

for (const scheme of ['light', 'dark'] as const) {
  test(`the full screen reads back with the app detector, ${scheme}`, async ({ page }, testInfo) => {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: 'reduce' });
    const files: string[] = [];
    for (const viewport of [{ width: 960, height: 640 }, { width: 1200, height: 780 }]) {
      await page.setViewportSize(viewport);
      await scene(page, 'qr-link', `&theme=${scheme}`);
      const find = page.getByRole('searchbox', { name: 'Find a code by name, app or kind' });
      await find.fill('Scan proof');
      await page.keyboard.press('Enter');
      const full = page.getByRole('dialog', { name: 'Scan proof' });
      await expect(full).toBeVisible();
      await expect(full.locator('.qr-pic[data-drawn="true"]')).toBeVisible();
      await expect(full).toHaveCSS('background-color', 'rgb(255, 255, 255)');
      const corner = await full.locator('canvas').evaluate((element) => {
        const canvas = element as HTMLCanvasElement;
        return Array.from(canvas.getContext('2d')!.getImageData(0, 0, 1, 1).data);
      });
      expect(corner).toEqual([255, 255, 255, 255]);
      const box = (await full.locator('.qr-pic').boundingBox())!;
      expect(box.width).toBeGreaterThan(300);
      const shot = testInfo.outputPath(`qr-full-${scheme}-${viewport.width}.png`);
      await full.screenshot({ path: shot });
      files.push(shot);
    }
    const root = process.cwd();
    const output = execFileSync(
      'cargo',
      ['run', '--quiet', '--manifest-path', path.join('src-tauri', 'Cargo.toml'), '--example', 'qr_scan', '--', ...files],
      {
        cwd: root,
        env: {
          ...process.env,
          CARGO_INCREMENTAL: '0',
          CARGO_PROFILE_DEV_DEBUG: 'line-tables-only',
          CARGO_PROFILE_TEST_DEBUG: 'line-tables-only',
        },
        encoding: 'utf8',
        timeout: 180_000,
      },
    );
    const read = output.split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
    expect(read).toEqual(Array(files.length).fill('https://ex.t/m'));
  });
}
