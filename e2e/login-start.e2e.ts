// The "Start when I log in" switch and the hidden window, driven through the pretend core.
import { expect, test } from '@playwright/test';
import { devCalls, openApp, SHELF_COUNTS } from './support';

async function openTimes(page: import('@playwright/test').Page) {
  await page.getByRole('button', { name: 'Coming Up' }).click();
  await page.getByRole('button', { name: 'When to tell you' }).click();
  await expect(page.getByRole('heading', { name: 'When to tell you' })).toBeVisible();
}

test('the login switch sits under notices, reads live, and works by keyboard', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS, reminders: {} });
  await openTimes(page);
  const notices = page.getByRole('switch', { name: 'Show notices on this computer' });
  const login = page.getByRole('switch', { name: 'Start when I log in' });
  await expect(notices).toBeVisible();
  await expect(login).toBeVisible();
  const boxes = await Promise.all([notices.boundingBox(), login.boundingBox()]);
  expect(boxes[1]!.y).toBeGreaterThan(boxes[0]!.y);
  await expect(login).toHaveAttribute('aria-checked', 'false');
  await expect(page.getByText('Ligpit starts hidden, so notices can reach you.')).toBeVisible();
  expect((await devCalls(page, 'login_start_get')).length).toBeGreaterThan(0);

  await login.focus();
  await page.keyboard.press('Space');
  await expect(login).toHaveAttribute('aria-checked', 'true');
  expect(await devCalls(page, 'login_start_set')).toEqual([{ enabled: true }]);
  await page.keyboard.press('Space');
  await expect(login).toHaveAttribute('aria-checked', 'false');
  expect(await devCalls(page, 'login_start_set')).toEqual([{ enabled: true }, { enabled: false }]);
});

test('a refused change says so and shows the computer’s real state', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    reminders: {},
    failures: { login_start_set: 'loginStartRefused' },
  });
  await openTimes(page);
  const login = page.getByRole('switch', { name: 'Start when I log in' });
  await expect.poll(async () => (await devCalls(page, 'login_start_get')).length).toBeGreaterThan(0);
  const ready = (await devCalls(page, 'login_start_get')).length;
  await login.click();
  await expect(page.getByText("Your computer didn't allow that change.")).toBeVisible();
  await expect(login).toHaveAttribute('aria-checked', 'false');
  expect((await devCalls(page, 'login_start_get')).length).toBe(ready + 1);
});

test('an app outside Applications says to move it there first', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    reminders: {},
    failures: { login_start_set: 'notInApplications' },
  });
  await openTimes(page);
  const login = page.getByRole('switch', { name: 'Start when I log in' });
  await login.click();
  await expect(page.getByText('Ligpit must be in Applications first.')).toBeVisible();
  await expect(login).toHaveAttribute('aria-checked', 'false');
});

test('a login file turned off in System Settings says where to allow it', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    reminders: {},
    failures: { login_start_set: 'loginStartNeedsApproval' },
  });
  await openTimes(page);
  const login = page.getByRole('switch', { name: 'Start when I log in' });
  await login.click();
  await expect(
    page.getByText('Ligpit is turned off in System Settings. Turn it on under General → Login Items.'),
  ).toBeVisible();
  await expect(login).toHaveAttribute('aria-checked', 'false');
});

for (const theme of ['light', 'dark'] as const) {
  test(`the login switch holds at 200% text in the smallest window in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 600 });
    await page.emulateMedia({ colorScheme: theme });
    await openApp(page, { shelves: SHELF_COUNTS, reminders: {}, textSize: 200 });
    await openTimes(page);
    const login = page.getByRole('switch', { name: 'Start when I log in' });
    await expect(login).toBeVisible();
    await expect(page.getByText('Ligpit starts hidden, so notices can reach you.')).toBeVisible();
    const fits = await page.locator('.times').evaluate((panel) => {
      const box = panel.getBoundingClientRect();
      const controls = [...panel.querySelectorAll<HTMLElement>('button[role="switch"], label, select, p')];
      return {
        horizontal: panel.scrollWidth <= panel.clientWidth + 1,
        inside: controls.every((el) => {
          const r = el.getBoundingClientRect();
          return r.left >= box.left - 1 && r.right <= box.right + 1;
        }),
        insideWindow: box.left >= -1 && box.right <= window.innerWidth + 1,
      };
    });
    expect(fits).toEqual({ horizontal: true, inside: true, insideWindow: true });
  });
}

test('a login start draws nothing, opens the Vault, and shows the window when asked', async ({ page }) => {
  await page.addInitScript((value) => {
    window.__LIGPIT_SETUP__ = value;
  }, { shelves: SHELF_COUNTS, reminders: {}, windowVisible: false });
  await page.goto('/e2e/app.html');
  await page.waitForFunction(() => Boolean(window.ligpitDev));
  await expect(page.locator('html')).toHaveAttribute('data-window-hidden', 'true');
  expect(await page.locator('.win').evaluate((el) => getComputedStyle(el).display)).toBe('none');
  expect(await page.evaluate(() => document.getAnimations().length)).toBe(0);
  expect((await devCalls(page, 'window_visibility_get')).length).toBeGreaterThan(0);
  await expect.poll(async () => (await devCalls(page, 'vault_status')).length).toBeGreaterThan(0);
  await expect.poll(async () => (await devCalls(page, 'coming_up')).length).toBeGreaterThan(0);

  await page.evaluate(() => window.ligpitDev!.setWindowVisible(true));
  await expect(page.locator('.win')).toBeVisible();
  await expect(page.locator('html')).not.toHaveAttribute('data-window-hidden');
});
