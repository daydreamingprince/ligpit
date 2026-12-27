// Keyboard-only journeys, names, states, 200% text, real contrast, high contrast and reduced motion
// for every 0.2 screen.
import { expect, test, type Page } from '@playwright/test';
import { auditPage } from './audit';
import { layoutIssues } from './layout';
import { measureControlEdges, measureTextContrast } from './realContrast';
import {
  devCalls, devHold, devRelease, modKey, openApp, SHELF_COUNTS,
} from './support';

test.setTimeout(300_000);

const THEMES = ['light', 'dark'] as const;
type Theme = (typeof THEMES)[number];
const SIZE_200 = { width: 1280, height: 800 };
const SMALL = { width: 960, height: 640 };

interface FocusInfo {
  body: boolean;
  tag: string;
  cls: string;
  role: string;
  name: string;
  ring: boolean;
  outline: string;
}

async function focusInfo(page: Page): Promise<FocusInfo> {
  return page.evaluate(() => {
    const el = document.activeElement as HTMLElement | null;
    if (!el || el === document.body || el === document.documentElement) {
      return { body: true, tag: el?.tagName ?? '', cls: '', role: '', name: '', ring: false, outline: '' };
    }
    const style = getComputedStyle(el);
    const outlined = (node: Element) => {
      const s = getComputedStyle(node);
      return s.outlineStyle !== 'none' && parseFloat(s.outlineWidth) >= 1;
    };
    let ring = outlined(el);
    if (!ring) {
      for (let parent = el.parentElement; parent; parent = parent.parentElement) {
        if (parent.matches(':focus-within') && outlined(parent)) {
          ring = true;
          break;
        }
      }
    }
    const labels = el instanceof HTMLInputElement || el instanceof HTMLSelectElement || el instanceof HTMLTextAreaElement
      ? [...(el.labels ?? [])].map((label) => label.textContent ?? '').join(' ')
      : '';
    const role = el.getAttribute('role')
      ?? (el.tagName === 'BUTTON' ? 'button'
        : el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' ? 'textbox'
          : el.tagName === 'SELECT' ? 'combobox'
            : '');
    const labelledby = el.getAttribute('aria-labelledby');
    const by = labelledby
      ? labelledby.split(/\s+/).map((id) => document.getElementById(id)?.textContent ?? '').join(' ').trim().replace(/\s+/g, ' ')
      : '';
    const own = by
      || el.getAttribute('aria-label')
      || labels
      || (el instanceof HTMLInputElement ? el.value || el.placeholder : '')
      || (el instanceof HTMLSelectElement ? el.selectedOptions[0]?.textContent ?? '' : '')
      || el.textContent
      || '';
    return {
      body: false,
      tag: el.tagName,
      cls: typeof el.className === 'string' ? el.className : '',
      role,
      name: own.trim().replace(/\s+/g, ' ').slice(0, 140),
      ring,
      outline: `${style.outlineStyle} ${style.outlineWidth} ${style.outlineColor}`,
    };
  });
}

async function liveText(page: Page): Promise<string> {
  return page.evaluate(() =>
    [...document.querySelectorAll('[aria-live], [role="status"], [role="alert"]')]
      .map((el) => (el.textContent ?? '').trim().replace(/\s+/g, ' '))
      .filter(Boolean)
      .join(' | '),
  );
}

type Want = string | RegExp | ((info: FocusInfo) => boolean);
const wants = (info: FocusInfo, want: Want) =>
  typeof want === 'function' ? want(info) : want instanceof RegExp ? want.test(info.name) : info.name === want;

async function pressTab(page: Page, shift = false) {
  const webkit = page.context().browser()?.browserType().name() === 'webkit';
  await page.keyboard.press(webkit ? (shift ? 'Alt+Shift+Tab' : 'Alt+Tab') : (shift ? 'Shift+Tab' : 'Tab'));
}

async function tabUntil(page: Page, want: Want, options: { shift?: boolean; limit?: number } = {}): Promise<FocusInfo> {
  const limit = options.limit ?? 90;
  for (let i = 0; i < limit; i += 1) {
    await pressTab(page, options.shift);
    const info = await focusInfo(page);
    if (info.body) continue;
    if (wants(info, want)) return info;
  }
  throw new Error(`Tab did not reach ${String(want)}`);
}

async function focusQrField(page: Page) {
  const now = await focusInfo(page);
  if (now.name.includes('Find a code')) return;
  await tabUntil(page, (info) => info.name.includes('Find a code'), { shift: true, limit: 40 }).catch(async () => {
    await tabUntil(page, (info) => info.name.includes('Find a code'), { limit: 80 });
  });
}

async function replaceType(page: Page, text: string) {
  await page.keyboard.press(`${await modKey(page)}+a`);
  await page.keyboard.type(text);
}

async function waitScene(page: Page, scene: string, timeout = 10_000) {
  await page.waitForFunction(() => Boolean(window.ligpitDev), undefined, { timeout });
  if (scene.startsWith('update-about')) {
    await page.locator('.about').waitFor({ state: 'visible', timeout });
  } else if (scene.startsWith('update-')) {
    await page.locator('.upd, .about').first().waitFor({ state: 'visible', timeout });
  } else if (scene === 'due-editor') {
    await page.locator('.filed .reminder').waitFor({ state: 'visible', timeout });
  } else if (scene === 'due-editor-add') {
    await page.locator('.filed .reminder').waitFor({ state: 'visible', timeout });
  } else if (scene === 'filed-amount') {
    await page.locator('.filed .cur-line .quiet-link').waitFor({ state: 'visible', timeout });
  } else if (scene === 'filed-amount-add') {
    await page.locator('.filed .cur-line .filed-link').waitFor({ state: 'visible', timeout });
  } else if (scene === 'filed-amount-ask') {
    await page.locator('.filed .cur-ask').waitFor({ state: 'visible', timeout });
  } else if (scene === 'moneypage-year') {
    await page.locator('.mp-month').first().waitFor({ state: 'visible', timeout });
  } else if (scene === 'moneypage-paper') {
    await page.locator('.behind-paper').first().waitFor({ state: 'visible', timeout });
  } else if (scene === 'moneypage-empty') {
    await page.locator('.mp-jump').waitFor({ state: 'visible', timeout });
  } else if (scene === 'moneypage-settle') {
    await page.locator('.mp-settle').waitFor({ state: 'visible', timeout });
  } else if (scene === 'moneypage-covered') {
    await page.locator('.mp-total', { hasText: '•••' }).first().waitFor({ state: 'visible', timeout });
  } else if (scene.startsWith('moneypage')) {
    await page.locator('.mp-rc').waitFor({ state: 'visible', timeout });
    if (scene !== 'moneypage-new') await page.locator('.mp-rc .mp-line').first().waitFor({ state: 'visible', timeout });
  } else if (scene === 'due-blocked') {
    await page.locator('.times-blocked').waitFor({ state: 'visible', timeout });
  } else if (scene === 'due-later') {
    await page.locator('.due-more').waitFor({ state: 'visible', timeout });
  } else if (scene === 'due-paid') {
    await page.locator('.coming').waitFor({ state: 'visible', timeout });
    await page.waitForTimeout(900);
  } else if (scene === 'qr-dropped') {
    await page.locator('.qr-drop').waitFor({ state: 'visible', timeout });
  } else if (scene === 'about') {
    await page.locator('.about').waitFor({ state: 'visible', timeout });
  } else if (scene === 'remove-only' || scene === 'remove-no-bin') {
    await page.locator('.stage [data-remove]').waitFor({ state: 'visible', timeout });
  } else {
    await page.waitForTimeout(550);
  }
  await page.evaluate(() => Promise.all(
    document.getAnimations()
      .filter((animation) => animation.effect?.getTiming().iterations !== Infinity)
      .map((animation) => animation.finished.catch(() => {})),
  ));
}

async function scene(page: Page, name: string, theme: Theme = 'light', textSize = 100) {
  await page.goto(`/dev.html?scene=${name}&theme=${theme}&size=${textSize}`);
  await waitScene(page, name);
}

// ---------------------------------------------------------------------------
// 1. Accessibility tree names on every 0.2 screen.
// ---------------------------------------------------------------------------

const AX_SCENES = [
  'amount-known', 'amount-unknown', 'amount-doubt',
  'filed-amount', 'filed-amount-add', 'filed-amount-ask',
  'moneypage', 'moneypage-new', 'moneypage-empty', 'moneypage-year', 'moneypage-paper', 'moneypage-settle',
  'due-desk', 'due-list', 'due-later', 'due-times', 'due-blocked', 'due-none', 'due-editor', 'due-editor-add',
  'qr', 'qr-empty', 'qr-sealed', 'qr-link', 'qr-dropped', 'desk-has-code',
  'update-ask', 'update-available', 'update-aside', 'update-downloading', 'update-downloading-unsized',
  'update-restart', 'update-restart-busy', 'update-next-open', 'update-done', 'update-offline',
  'update-stopped', 'update-disk-full', 'update-cannot-replace', 'update-windows-restart',
  'update-windows-waiting', 'update-windows-cannot', 'update-about-off', 'update-about-on',
  'update-about-newer', 'update-about-no-internet',
  'remove-only', 'remove-no-bin', 'about',
];

function unnamedInSnapshot(snapshot: string): string[] {
  const roles = 'button|link|textbox|searchbox|combobox|checkbox|switch|radio|menuitem|menuitemradio|option|tab|slider|spinbutton|img';
  const check = new RegExp(`^- (?:${roles})(?:\\s*$|:|\\s+\\[)`);
  return snapshot
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => check.test(line));
}

test('every 0.2 screen has named controls in the accessibility tree, without unnamed buttons or pictures', async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 780 });
  for (const theme of THEMES) {
    for (const name of AX_SCENES) {
      await scene(page, name, theme);
      if (name === 'remove-only' || name === 'remove-no-bin') {
        await page.locator('.stage [data-remove]').click();
        await page.locator('.remove-card').waitFor();
      }
      const issues = await auditPage(page);
      expect(issues, `${name} ${theme} audit`).toEqual([]);
      const snapshot = await page.locator('body').ariaSnapshot();
      expect(unnamedInSnapshot(snapshot), `${name} ${theme} accessibility tree`).toEqual([]);
      expect(snapshot, `${name} ${theme} has a named picture or landmark where expected`).not.toMatch(/- img\s*$/m);
    }
  }
});

for (const theme of THEMES) {
  test(`places that are not controls can take focus without a frame in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 780 });
    await scene(page, 'amount-known', theme);
    await page.locator('.say').evaluate((el) => {
      const say = el as HTMLElement;
      if (say.tabIndex < 0) say.tabIndex = -1;
      say.focus();
    });
    let focused = await focusInfo(page);
    expect(focused.cls).toContain('say');
    expect(focused.ring).toBe(false);
    expect(focused.outline).toContain('none');

    await scene(page, 'qr-empty', theme);
    await page.locator('.qr').focus();
    focused = await focusInfo(page);
    expect(focused.role).toBe('region');
    expect(focused.name).toBe('QR codes');
    expect(focused.ring).toBe(false);
    expect(focused.outline).toContain('none');
  });
}

// ---------------------------------------------------------------------------
// 2. Keyboard only journeys in light and dark.
// ---------------------------------------------------------------------------

for (const theme of THEMES) {
  test(`keyboard only: the amount sentence and a filed paper work in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 780 });

    await scene(page, 'amount-unknown', theme);
    await tabUntil(page, (info) => info.role === 'textbox' && info.name.startsWith('Amount'));
    let focused = await focusInfo(page);
    expect(focused.ring, 'the amount word has a visible focus ring').toBe(true);
    await tabUntil(page, (info) => info.name === 'Which currency? Choose');
    focused = await focusInfo(page);
    expect(focused.ring).toBe(true);
    await page.keyboard.press('Enter');
    const menu = page.getByRole('dialog', { name: 'Currency and direction' });
    await expect(menu).toBeVisible();
    await expect(menu).toHaveAttribute('aria-modal', 'true');
    expect((await focusInfo(page)).name).toBe('PHP Philippine Peso');
    await page.keyboard.press('ArrowDown');
    expect((await focusInfo(page)).name).toBe('USD US Dollar');
    await page.keyboard.press('Enter');
    await expect(page.locator('.sentence')).toContainText('$1,240.00');
    await expect.poll(async () => (await focusInfo(page)).name).toMatch(/^USD, money out\. Change$/);
    expect((await focusInfo(page)).ring).toBe(true);

    await page.keyboard.press('Enter');
    await expect(menu).toBeVisible();
    await tabUntil(page, (info) => info.name === 'Other currency, three letters');
    await page.keyboard.type('xx');
    await pressTab(page);
    await page.keyboard.press('Enter');
    await expect(page.getByRole('alert').filter({ hasText: 'No currency has those letters.' })).toBeVisible();
    focused = await focusInfo(page);
    expect(focused.name).toBe('Use');
    expect(focused.ring).toBe(true);
    await page.keyboard.press('Escape');
    await expect(menu).toHaveCount(0);
    await expect(page.getByRole('button', { name: /^USD, money out\. Change$/ })).toBeFocused();

    await scene(page, 'amount-known', theme);
    await tabUntil(page, (info) => info.role === 'textbox' && info.name.startsWith('Amount'));
    await replaceType(page, 'about ten');
    await page.keyboard.press('Enter');
    const alert = page.getByRole('alert').filter({ hasText: 'can’t read that amount' });
    await expect(alert).toBeVisible();
    focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(focused.cls).toContain('say');
    expect(focused.ring, 'the sentence is not a control, so it has no frame').toBe(false);
    expect(focused.outline).toContain('none');

    await scene(page, 'filed-amount-add', theme);
    await tabUntil(page, (info) => info.name === 'Add the amount');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('textbox', { name: /^Amount/ })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.type('12.50');
    await page.keyboard.press('Enter');
    await expect(page.getByText('Amount saved.')).toBeVisible();
    focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(focused.ring).toBe(true);

    await tabUntil(page, (info) => info.name === 'Which currency? Choose');
    await page.keyboard.press('Enter');
    await expect(menu).toBeVisible();
    expect((await focusInfo(page)).name).toBe('PHP Philippine Peso');
    await page.keyboard.press('Escape');
    await expect(menu).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Which currency? Choose' })).toBeFocused();
    await page.keyboard.press('Enter');
    await page.keyboard.press('Enter');
    await expect(page.getByText('Currency saved.')).toBeVisible();
    await expect(page.getByRole('button', { name: 'PHP, money out. Change' })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    expect(await liveText(page)).toContain('Currency saved.');

    await tabUntil(page, (info) => info.role === 'textbox' && info.name.startsWith('Amount'));
    await replaceType(page, 'about ten');
    await page.keyboard.press('Enter');
    await expect(page.getByText(/can’t read that amount/)).toBeVisible();
    focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(focused.ring).toBe(true);
  });

  test(`keyboard only: Money, its states and messages work in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 780 });
    await scene(page, 'moneypage', theme);
    let focused = await focusInfo(page);
    expect(focused.cls).toContain('mp-line');
    expect(focused.ring).toBe(true);
    const first = focused.name;

    await page.keyboard.press('ArrowDown');
    focused = await focusInfo(page);
    expect(focused.cls).toContain('mp-line');
    expect(focused.name).not.toBe(first);
    expect(focused.ring).toBe(true);
    await page.keyboard.press('ArrowUp');
    expect((await focusInfo(page)).name).toBe(first);

    await page.keyboard.press('Enter');
    await expect(page.locator('.behind')).toBeVisible();
    await tabUntil(page, (info) => info.role === 'button' && info.name.startsWith('Close '));
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Enter');
    await expect(page.locator('.behind')).toHaveCount(0);
    await expect.poll(async () => (await focusInfo(page)).cls).toContain('mp-line');
    focused = await focusInfo(page);
    expect(focused.name).toBe(first);
    expect(focused.ring).toBe(true);

    await page.keyboard.press('ArrowRight');
    await expect(page.locator('.mp-jump')).toBeVisible();
    await expect.poll(async () => (await focusInfo(page)).name).toBe('Go to December 2026');
    focused = await focusInfo(page);
    expect(focused.role).toBe('button');
    expect(focused.ring).toBe(true);
    await page.keyboard.press('ArrowLeft');
    await expect.poll(async () => (await focusInfo(page)).cls).toContain('mp-line');
    focused = await focusInfo(page);
    expect(focused.ring).toBe(true);

    await page.keyboard.press('y');
    await expect(page.locator('.mp-month')).toHaveCount(12);
    await expect.poll(async () => (await focusInfo(page)).name).toMatch(/^January, /);
    focused = await focusInfo(page);
    expect(focused.cls).toContain('mp-month');
    expect(focused.ring).toBe(true);
    await page.keyboard.press('y');
    await expect(page.locator('.mp-rc .mp-line').first()).toBeVisible();
    await expect.poll(async () => (await focusInfo(page)).cls).toContain('mp-line');
    focused = await focusInfo(page);
    expect(focused.ring).toBe(true);

    await page.keyboard.press('i');
    await expect(page.locator('.mp-center').first()).toContainText('Money in');
    await expect.poll(async () => (await focusInfo(page)).cls).toContain('mp-line');
    focused = await focusInfo(page);
    expect(focused.ring).toBe(true);
    await page.keyboard.press('i');
    await expect(page.locator('.mp-center').first()).toContainText('Spending');
    await expect.poll(async () => (await focusInfo(page)).cls).toContain('mp-line');
    focused = await focusInfo(page);
    expect(focused.ring).toBe(true);

    await page.keyboard.press('h');
    await expect(page.getByRole('button', { name: /Cover amounts/ })).toHaveAttribute('aria-pressed', 'true');
    expect((await focusInfo(page)).name).toContain('amount covered');
    await page.keyboard.press('h');

    // The questions sit before the receipt in the page order.
    await tabUntil(page, (info) => info.name === 'Yes, count it once', { limit: 160 });
    await page.keyboard.press('Space');
    await expect.poll(() => liveText(page)).toContain('Counted once.');
    await expect.poll(async () => (await focusInfo(page)).cls).toContain('mp-line');
    focused = await focusInfo(page);
    expect(focused.ring).toBe(true);
    await page.keyboard.press(`${await modKey(page)}+z`);
    await expect.poll(() => liveText(page)).toContain('Taken back.');
    await expect.poll(async () => (await focusInfo(page)).cls).toContain('mp-line');
    focused = await focusInfo(page);
    expect(focused.ring).toBe(true);

    await tabUntil(page, (info) => info.name.startsWith('Corner Hardware Uno') && !info.name.includes('Show the paper'), { limit: 160 });
    await page.keyboard.press('Enter');
    const settle = page.getByRole('region', { name: 'Settle Corner Hardware Uno' });
    await expect(settle).toBeVisible();
    await expect.poll(async () => (await focusInfo(page)).name).toBe('Philippine Peso');
    focused = await focusInfo(page);
    expect(focused.cls).toContain('mp-code');
    expect(focused.ring).toBe(true);
    await page.keyboard.press('Enter');
    await expect(settle.getByRole('button', { name: 'Philippine Peso' })).toHaveAttribute('aria-pressed', 'true');
    await tabUntil(page, (info) => info.name === 'Save');
    await expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Enter');
    await expect.poll(() => liveText(page)).toContain('Corner Hardware Uno is counted.');
    await expect(page.getByRole('region', { name: 'Settle Northgate Water' })).toBeVisible();
    await expect(page.getByRole('textbox', { name: /^Amount/ })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Escape');
    await expect(page.locator('.mp-settle')).toHaveCount(0);
    await expect.poll(async () => (await focusInfo(page)).cls).toContain('mp-line');
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press(`${await modKey(page)}+z`);
    await expect.poll(() => liveText(page)).toContain('Taken back.');

    await scene(page, 'moneypage-new', theme);
    focused = await focusInfo(page);
    expect(focused.cls).toContain('money');
    expect(focused.role).toBe('region');
    expect(focused.name).toBe('Money');
    expect(focused.ring).toBe(false);
    expect(focused.outline).toContain('none');
  });

  test(`keyboard only: Coming Up, reminders and settings work in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 780 });
    await scene(page, 'due-list', theme);
    let focused = await focusInfo(page);
    expect(focused.name).toMatch(/^Northlight power bill/);
    expect(focused.ring).toBe(true);
    await page.keyboard.press('ArrowDown');
    focused = await focusInfo(page);
    expect(focused.name).toMatch(/^Meridian water bill/);
    expect(focused.ring).toBe(true);
    await page.keyboard.press('ArrowUp');

    await tabUntil(page, (info) => info.name === 'Remind me later: Northlight power bill');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('group', { name: 'Remind me again' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Remind me later: Northlight power bill' })).toHaveAttribute('aria-expanded', 'true');
    focused = await focusInfo(page);
    expect(focused.name).toMatch(/^Tomorrow/);
    expect(focused.ring).toBe(true);
    await page.keyboard.press('Escape');
    await expect(page.getByRole('group', { name: 'Remind me again' })).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'Remind me later: Northlight power bill' })).toBeFocused();

    await tabUntil(page, (info) => info.name === 'Change the date: Northlight power bill');
    await page.keyboard.press('Enter');
    focused = await focusInfo(page);
    expect(focused.role).toBe('textbox');
    expect(focused.ring).toBe(true);
    await tabUntil(page, (info) => info.name === 'Save date');
    await page.keyboard.press('Enter');
    await expect.poll(() => liveText(page)).toContain('Date changed');
    focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(focused.ring).toBe(true);

    await tabUntil(page, (info) => info.name === 'Paid: Northlight power bill', { shift: true, limit: 120 }).catch(async () => {
      await tabUntil(page, (info) => info.name === 'Paid: Northlight power bill', { limit: 120 });
    });
    await page.keyboard.press('Enter');
    await expect(page.getByRole('button', { name: /^Northlight power bill/ })).toHaveCount(0);
    await expect.poll(() => liveText(page)).toContain('Marked paid.');
    focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(focused.ring).toBe(true);
    await page.keyboard.press(`${await modKey(page)}+z`);
    await expect(page.getByRole('button', { name: /^Northlight power bill/ })).toBeVisible();
    await expect.poll(() => liveText(page)).toContain('Put back.');
    focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(focused.ring).toBe(true);

    await scene(page, 'due-none', theme);
    focused = await focusInfo(page);
    expect(focused.cls).toBe('coming');
    expect(focused.role).toBe('region');
    expect(focused.name).toBe('Coming Up');
    expect(focused.ring).toBe(false);
    expect(focused.outline).toContain('none');

    await scene(page, 'due-times', theme);
    focused = await focusInfo(page);
    expect(focused.tag).toBe('H2');
    expect(focused.name).toBe('When to tell you');
    expect(focused.ring).toBe(false);
    expect(focused.outline).toContain('none');
    await pressTab(page);
    const notices = page.getByRole('switch', { name: 'Show notices on this computer' });
    await expect(notices).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Enter');
    await expect(notices).toHaveAttribute('aria-checked', 'true');
    await expect.poll(() => liveText(page)).toContain('On. Notices appear only while Ligpit is running.');
    await expect(notices).toBeFocused();
    focused = await focusInfo(page);
    expect(focused.ring).toBe(true);
    await page.keyboard.press('Space');
    await expect(notices).toHaveAttribute('aria-checked', 'false');
    await pressTab(page);
    const login = page.getByRole('switch', { name: 'Start when I log in' });
    await expect(login).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Space');
    await expect(login).toHaveAttribute('aria-checked', 'true');
    await expect.poll(async () => (await devCalls(page, 'login_start_set')).length).toBe(1);
    await expect(login).toBeFocused();
    await pressTab(page);
    focused = await focusInfo(page);
    expect(focused.tag).toBe('SELECT');
    expect(focused.ring).toBe(true);
    const lead = page.locator('#lead-bills');
    const before = await lead.inputValue();
    // The list is the system's own. On a Mac an arrow only opens it and saves nothing;
    // on Windows an arrow on the closed list picks the next choice, which is saved once.
    const picks = process.platform === 'win32';
    await page.keyboard.press('ArrowDown');
    await expect(lead).toBeFocused();
    if (picks) await expect(lead).not.toHaveValue(before);
    else await expect(lead).toHaveValue(before);
    await expect.poll(async () => (await devCalls(page, 'set_reminder_times')).length).toBe(picks ? 1 : 0);
    // The system commits a choice with its own change event; that is what saves it.
    await lead.selectOption('[{"days":14}]');
    await expect.poll(async () => (await devCalls(page, 'set_reminder_times')).length).toBe(picks ? 2 : 1);
    await expect(lead).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(page.getByRole('heading', { name: 'When to tell you' })).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'When to tell you' })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);

    await scene(page, 'due-blocked', theme);
    await expect(page.getByRole('switch', { name: 'Show notices on this computer' })).toHaveAttribute('aria-checked', 'true');
    await expect(page.getByText(/Desktop notifications are off for Ligpit/)).toBeVisible();

    await scene(page, 'due-desk', theme);
    await tabUntil(page, (info) => info.name.startsWith('Coming Up: Northlight power bill.'));
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Enter');
    await expect(page.getByRole('heading', { name: 'Coming Up' })).toBeVisible();
    await expect(page.locator('.due-open').first()).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(page.locator('.deskcal')).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
  });

  test(`keyboard only: QR Codes layers, names, states and announcements work in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 780 });
    await page.emulateMedia({ colorScheme: theme });
    await openApp(page, { shelves: SHELF_COUNTS, codes: true });
    await page.waitForTimeout(400);
    await tabUntil(page, (info) => info.role === 'button' && info.name === 'QR codes');
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Enter');
    const field = page.getByRole('searchbox', { name: 'Find a code by name, app or kind' });
    await expect(field).toBeFocused();
    expect((await focusInfo(page)).ring, 'the search box shows its ring around the field').toBe(true);
    await page.keyboard.type('corner');
    await expect(page.locator('.qr-row[aria-current="true"]')).toContainText('Corner Store Sample');
    await page.keyboard.press('ArrowDown');
    const row = page.locator('.qr-row[aria-current="true"]');
    await expect(row).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Enter');
    const full = page.getByRole('dialog', { name: 'Corner Store Sample · Sample Pay' });
    await expect(full).toBeVisible();
    await expect(full.getByRole('button', { name: /Close/ })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Escape');
    await expect(full).toHaveCount(0);
    await expect(row).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await focusQrField(page);
    await replaceType(page, 'tita');
    await expect(page.locator('.qr-row[aria-current="true"]')).toContainText('Tita Sample');
    await page.keyboard.press('Enter');
    const choice = page.getByRole('dialog', { name: '2 codes are named Tita Sample. Which one?' });
    await expect(choice).toBeVisible();
    await expect(choice.getByRole('button', { name: /^1:/ })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Escape');
    await expect(choice).toHaveCount(0);
    await expect(field).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(field).toHaveValue('');
    await page.keyboard.press('Escape');
    await expect(page.getByRole('button', { name: 'QR codes' }).first()).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);

    await scene(page, 'qr-link', theme);
    const linkField = page.getByRole('searchbox', { name: 'Find a code by name, app or kind' });
    await expect(linkField).toBeFocused();
    await page.keyboard.type('school');
    await expect(page.locator('.qr-row[aria-current="true"]')).toContainText('Sample School');
    await tabUntil(page, (info) => info.name === 'Show the full address');
    await page.keyboard.press('Enter');
    await expect(page.locator('.qr-url')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Open this link' })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await tabUntil(page, (info) => info.name === 'Change the name or kind');
    await page.keyboard.press('Enter');
    const nameInput = page.getByRole('textbox', { name: 'Name' });
    await expect(nameInput).toBeFocused();
    await replaceType(page, 'Teacher Sample');
    await pressTab(page);
    await expect(page.getByRole('textbox', { name: 'App' })).toBeFocused();
    await pressTab(page);
    await expect(page.getByRole('button', { name: 'Save' })).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(page.getByText('Name and kind saved.')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Change the name or kind' })).toBeFocused();
    expect(await liveText(page)).toContain('Name and kind saved.');
    await page.keyboard.press(`${await modKey(page)}+z`);
    await expect(page.getByText('Taken back.').first()).toBeVisible();
    await expect.poll(() => liveText(page)).toContain('Taken back.');
    let focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(focused.ring).toBe(true);

    await focusQrField(page);
    await replaceType(page, 'corner');
    await expect(page.locator('.qr-row[aria-current="true"]')).toContainText('Corner Store Sample');
    await tabUntil(page, (info) => info.name === 'This is not a code');
    await page.keyboard.press('Enter');
    await expect(page.getByText('Moved to Inbox. It is no longer in QR codes.').first()).toBeVisible();
    await expect.poll(() => liveText(page)).toContain('Moved to Inbox. It is no longer in QR codes.');
    focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(focused.ring).toBe(true);
    await page.keyboard.press(`${await modKey(page)}+z`);
    await expect(page.getByText('Taken back.').first()).toBeVisible();
    await expect.poll(() => liveText(page)).toContain('Taken back.');
    focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(focused.ring).toBe(true);

    await maybeDropScene(page, theme);
  });

  test(`keyboard only: update slip, About updates and switches work in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 780 });

    await scene(page, 'update-ask', theme);
    await tabUntil(page, (info) => info.name === 'No thanks');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('heading', { name: 'Check for new versions?' })).toHaveCount(0);
    let focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(focused.cls).toBe('win');

    await scene(page, 'update-available', theme);
    await tabUntil(page, (info) => info.name === 'See what’s new');
    await page.keyboard.press('Enter');
    const news = page.getByRole('dialog', { name: 'What’s new' });
    await expect(news).toBeVisible();
    await expect(news.getByRole('button', { name: /Desk/ })).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(news).toHaveCount(0);
    await expect(page.getByRole('button', { name: 'See what’s new' })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await tabUntil(page, (info) => info.name === 'Later');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('button', { name: 'Ligpit 0.3 is ready. Show it.' })).toBeFocused();
    await expect.poll(() => liveText(page)).toContain('Update put aside.');
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Enter');
    await expect(page.getByRole('button', { name: 'Update' })).toBeVisible();
    await tabUntil(page, (info) => info.name === 'Update');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('heading', { name: 'Getting Ligpit 0.3' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'Stop' })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    const bar = page.getByRole('progressbar', { name: 'Downloading Ligpit 0.3' });
    await expect(bar).toHaveAttribute('aria-valuetext', /MB/);
    await expect.poll(() => liveText(page)).toContain('Downloading Ligpit 0.3.');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('heading', { name: 'Ligpit 0.3 is ready' })).toBeVisible();
    await expect.poll(() => liveText(page)).toContain('Ligpit 0.3 is ready.');

    await scene(page, 'update-downloading-unsized', theme);
    const unsized = page.getByRole('progressbar', { name: 'Downloading Ligpit 0.3' });
    await expect(unsized).not.toHaveAttribute('aria-valuenow');
    await expect(unsized).toHaveAttribute('aria-valuetext', /MB so far/);

    await scene(page, 'update-restart', theme);
    await tabUntil(page, (info) => info.name === 'Restart to finish');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('heading', { name: 'Waiting for your papers' })).toBeVisible();
    await expect(page.getByRole('button', { name: 'When I next open Ligpit' })).toBeFocused();
    await expect.poll(() => liveText(page)).toContain('Ligpit restarts when your papers are done.');
    await page.keyboard.press('Space');
    await expect(page.getByRole('button', { name: /will be put in when you next open it\. Show the choice again\./ })).toBeFocused();
    await expect.poll(() => liveText(page)).toContain('Ligpit 0.3 will be put in when you next open it.');

    await scene(page, 'update-offline', theme);
    await tabUntil(page, (info) => info.name === 'Try again');
    await page.keyboard.press('Escape');
    await expect(page.getByRole('button', { name: 'Ligpit 0.3 was not downloaded. Show why.' })).toBeFocused();
    await expect.poll(() => liveText(page)).toContain('Update put aside.');
    expect((await focusInfo(page)).ring).toBe(true);

    await scene(page, 'update-done', theme);
    await expect(page.getByText('Updated to 0.3')).toBeVisible();
    await expect.poll(() => liveText(page)).toContain('Updated to Ligpit 0.3.');

    await scene(page, 'update-about-on', theme);
    await expect(page.locator('.about-close')).toBeFocused();
    await pressTab(page, true);
    await expect(page.getByRole('button', { name: 'Check now' })).toBeFocused();
    await pressTab(page);
    await expect(page.locator('.about-close')).toBeFocused();
    const check = page.getByRole('switch', { name: 'Check for new versions' });
    await expect(check).toHaveAttribute('aria-checked', 'true');
    await tabUntil(page, (info) => info.name === 'Check for new versions');
    await page.keyboard.press('Space');
    await expect(check).toHaveAttribute('aria-checked', 'false');
    await expect(page.getByText('Off. Ligpit asks GitHub only when you turn this on or press Check now.')).toBeVisible();
    await expect(check).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await tabUntil(page, (info) => info.name === 'Check now');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('button', { name: 'Check now' })).toHaveAttribute('aria-disabled', 'true');
    await expect(page.getByText('Looking…')).toBeVisible();
    await expect(page.getByText(/^You have the newest version, \d+\.\d+\.\d+/)).toBeVisible({ timeout: 3000 });
    await expect(page.getByRole('button', { name: 'Check now' })).toBeFocused();

    await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }] });
    await page.waitForTimeout(300);
    const aboutName = page.getByRole('button', { name: 'About Ligpit' });
    await tabUntil(page, (info) => info.name.startsWith('About Ligpit, version '));
    await page.keyboard.press('Enter');
    const about = page.getByRole('dialog', { name: 'Ligpit' });
    await expect(about).toBeVisible();
    await expect(about.getByRole('button', { name: /Close/ })).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(about).toHaveCount(0);
    await expect(aboutName).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
  });

  test(`keyboard only: Remove, its busy state, a refusal and Undo work in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 780 });
    await page.emulateMedia({ colorScheme: theme });
    await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }, { id: 2, key: 'receipt' }] });
    await page.waitForTimeout(300);
    await tabUntil(page, (info) => info.name.startsWith('Remove Hedge trimmer warranty'));
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Enter');
    const dialog = page.getByRole('alertdialog', { name: 'Remove this paper?' });
    await expect(dialog).toBeVisible();
    await expect(dialog.getByRole('button', { name: 'Keep it' })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await pressTab(page);
    const move = dialog.getByRole('button', { name: /^Move to (Trash|Recycle Bin)$/ });
    await expect(move).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);

    await devHold(page, 'remove_file');
    await page.keyboard.press('Enter');
    await expect(dialog).toHaveAttribute('aria-busy', 'true');
    await expect(dialog.getByText('Removing…')).toBeVisible();
    await expect(move).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await devRelease(page, 'remove_file');
    await expect(dialog).toHaveCount(0);
    await expect(page.locator('.slip.on')).toContainText(/Copy moved to the (Trash|Recycle Bin)\./);
    let focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(focused.cls).toBe('win');
    expect(await liveText(page)).toMatch(/Copy moved to the (Trash|Recycle Bin)\./);

    await tabUntil(page, (info) => info.cls.includes('slip-act'));
    await page.keyboard.press('Enter');
    await expect(page.locator('.slip.on')).toContainText('Put back.');
    await expect(page.locator('.stage [data-remove="1"]')).toBeVisible();
    focused = await focusInfo(page);
    expect(focused.body).toBe(false);
    expect(await liveText(page)).toContain('Put back.');

    await tabUntil(page, (info) => info.name.startsWith('Remove Hedge trimmer warranty'));
    await page.keyboard.press('Enter');
    await expect(dialog).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(page.locator('.stage [data-remove="1"]')).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);

    await scene(page, 'remove-no-bin', theme);
    await tabUntil(page, (info) => info.name.startsWith('Remove Hedge trimmer warranty'));
    await page.keyboard.press('Enter');
    const noBin = page.getByRole('alertdialog', { name: 'Ligpit can’t remove this' });
    await expect(noBin).toBeVisible();
    await expect(noBin).toContainText('nothing was removed');
    await expect(noBin.getByRole('button', { name: 'Close' })).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(noBin).toHaveCount(0);
    await expect(page.locator('.stage [data-remove="1"]')).toBeFocused();

    await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }], failures: { remove_file: 'noTrash' } });
    await page.waitForTimeout(300);
    await tabUntil(page, (info) => info.name.startsWith('Remove Hedge trimmer warranty'));
    await page.keyboard.press('Enter');
    await expect(dialog).toBeVisible();
    await pressTab(page);
    await page.keyboard.press('Enter');
    const refused = page.getByRole('alertdialog', { name: 'Ligpit can’t remove this' });
    await expect(refused).toBeVisible();
    await expect(refused).toContainText('nothing was removed');
    await expect.poll(() => liveText(page)).toContain('nothing was removed');
    await expect(refused.getByRole('button', { name: 'Close' })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
    await page.keyboard.press('Enter');
    await expect(refused).toHaveCount(0);
    await expect(page.locator('.stage [data-remove="1"]')).toBeFocused();
  });
}

async function maybeDropScene(page: Page, theme: Theme) {
  await scene(page, 'qr-dropped', theme);
  const sorted = page.getByRole('dialog', { name: /3 screenshots sorted, 1 paper added to your desk/ });
  await expect(sorted).toBeVisible();
  await expect(sorted.getByRole('button', { name: 'Done' })).toBeFocused();
  await pressTab(page);
  const undo = sorted.getByRole('button', { name: /Undo all 4/ });
  await expect(undo).toBeFocused();
  expect((await focusInfo(page)).ring).toBe(true);
  await page.keyboard.press('Escape');
  await expect(sorted).toHaveCount(0);
  expect((await focusInfo(page)).body).toBe(false);
}

// ---------------------------------------------------------------------------
// 3. Keyboard failure paths: focus stays on the trigger and the answer is announced.
// ---------------------------------------------------------------------------

for (const theme of THEMES) {
  test(`keyboard failures: Coming Up and login switches keep focus and say what happened in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 780 });
    await page.emulateMedia({ colorScheme: theme });
    await openApp(page, {
      shelves: SHELF_COUNTS,
      reminders: { items: [{ title: 'A bill', shelf: 'Bills', in: -2 }] },
      failures: { snooze_reminder: 'metadataFailed', set_reminder: 'metadataFailed' },
    });
    await page.waitForTimeout(300);
    await tabUntil(page, (info) => info.name === 'Coming Up');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('heading', { name: 'Coming Up' })).toBeVisible();
    await expect(page.locator('.due-open').first()).toBeFocused();
    await tabUntil(page, (info) => info.name === 'Remind me later: A bill');
    await page.keyboard.press('Enter');
    await tabUntil(page, (info) => info.name.startsWith('In 3 days'));
    await page.keyboard.press('Enter');
    await expect(page.getByText(/couldn’t be saved/)).toBeVisible();
    await expect(page.getByRole('button', { name: 'Remind me later: A bill' })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);

    await tabUntil(page, (info) => info.name === 'Change the date: A bill');
    await page.keyboard.press('Enter');
    await expect(page.getByLabel('Right date', { exact: true }).and(page.locator('input'))).toBeFocused();
    await tabUntil(page, (info) => info.name === 'Save date');
    await page.keyboard.press('Enter');
    await expect.poll(async () => (await devCalls(page, 'set_reminder')).length).toBe(1);
    await expect(page.getByText(/couldn’t be saved/)).toBeVisible();
    await expect(page.getByRole('button', { name: 'Change the date: A bill' })).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);

    await openApp(page, { shelves: SHELF_COUNTS, reminders: {}, failures: { login_start_set: 'loginStartRefused' } });
    await page.waitForTimeout(300);
    await tabUntil(page, (info) => info.name === 'Coming Up');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('heading', { name: 'Coming Up' })).toBeVisible();
    await expect(page.locator('.coming')).toBeFocused();
    await tabUntil(page, (info) => info.name === 'When to tell you');
    await page.keyboard.press('Enter');
    await expect(page.getByRole('heading', { name: 'When to tell you' })).toBeFocused();
    await tabUntil(page, (info) => info.name === 'Start when I log in');
    const login = page.getByRole('switch', { name: 'Start when I log in' });
    await expect(login).toHaveAttribute('aria-checked', 'false');
    await page.keyboard.press('Space');
    await expect(page.getByText("Your computer didn't allow that change.")).toBeVisible();
    await expect(login).toHaveAttribute('aria-checked', 'false');
    await expect(login).toBeFocused();
    expect((await focusInfo(page)).ring).toBe(true);
  });
}

// ---------------------------------------------------------------------------
// 4. 200% text and the smallest window.
// ---------------------------------------------------------------------------

const SIZE_SCENES = [
  'amount-known', 'amount-unknown', 'amount-doubt',
  'filed-amount', 'filed-amount-add', 'filed-amount-ask',
  'moneypage', 'moneypage-new', 'moneypage-empty', 'moneypage-year', 'moneypage-paper', 'moneypage-settle',
  'due-desk', 'due-list', 'due-later', 'due-times', 'due-blocked', 'due-none', 'due-editor',
  'qr', 'qr-empty', 'qr-sealed', 'qr-link', 'qr-dropped',
  'update-ask', 'update-available', 'update-downloading', 'update-restart', 'update-offline', 'update-done',
  'update-about-off', 'update-about-on', 'about',
  'remove-only', 'remove-no-bin', 'desk-has-code',
];

test('every 0.2 screen fits at 200% text in 1280x800 and in the smallest 960x640 window', async ({ page }) => {
  const issues: string[] = [];
  for (const [label, viewport, size] of [
    ['1280x800 at 200% text', SIZE_200, 200],
    ['960x640 at 100% text', SMALL, 100],
  ] as const) {
    await page.setViewportSize(viewport);
    for (const name of SIZE_SCENES) {
      await scene(page, name, 'light', size);
      if (name === 'remove-only' || name === 'remove-no-bin') {
        await page.locator('.stage [data-remove]').click();
        await page.locator('.remove-card').waitFor();
      }
      if (size === 200) await expect.poll(() => page.locator('body').evaluate((el) => getComputedStyle(el).fontSize)).toBe('28px');
      for (const issue of await layoutIssues(page)) issues.push(`${label} ${name}: ${issue}`);
    }
  }
  expect(issues).toEqual([]);
});

test('Tab reaches every control with visible focus at 200% and in the smallest window', async ({ page }) => {
  const names = [
    'amount-unknown', 'filed-amount-add', 'moneypage', 'moneypage-year', 'moneypage-settle', 'due-list', 'due-times', 'due-editor',
    'qr-link', 'qr-empty', 'update-available', 'update-downloading', 'update-about-on',
    'remove-only', 'about',
  ];
  const problems: string[] = [];
  for (const [label, viewport, size] of [
    ['1280x800 at 200% text', SIZE_200, 200],
    ['960x640 at 100% text', SMALL, 100],
  ] as const) {
    await page.setViewportSize(viewport);
    for (const name of names) {
      await scene(page, name, 'light', size);
      if (name === 'remove-only') {
        await page.locator('.scene [data-remove], .stage [data-remove]').first().click();
        await page.locator('.remove-card').waitFor();
      }
      if (name === 'about') {
        await page.locator('.about-close').waitFor();
      }
      const dialog = page.locator('[role="dialog"], [role="alertdialog"]').first();
      const inDialog = (await dialog.count()) > 0;
      const seen = new Set<string>();
      for (let i = 0; i < 140; i += 1) {
        await pressTab(page);
        const info = await focusInfo(page);
        if (info.body) {
          if (inDialog) problems.push(`${label} ${name}: Tab left the dialog to the document`);
          break;
        }
        if (inDialog) {
          const inside = await page.evaluate(() => {
            const active = document.activeElement;
            return [...document.querySelectorAll('[role="dialog"], [role="alertdialog"]')]
              .some((layer) => layer.contains(active));
          });
          if (!inside) problems.push(`${label} ${name}: Tab went outside the dialog to ${info.name}`);
        }
        const key = `${info.tag}|${info.cls}|${info.name}`;
        if (seen.has(key)) break;
        seen.add(key);
        if (!info.ring) problems.push(`${label} ${name}: no visible ring on ${info.tag}.${info.cls} "${info.name}"`);
        const placement = await page.evaluate(() => {
          const el = document.activeElement as HTMLElement;
          const box = el.getBoundingClientRect();
          const x = box.left + box.width / 2;
          const y = box.top + box.height / 2;
          const at = document.elementFromPoint(x, y);
          return {
            inside: box.left >= -2 && box.top >= -2 && box.right <= window.innerWidth + 2 && box.bottom <= window.innerHeight + 2,
            hit: !!at && (at === el || el.contains(at) || at.contains(el)),
            box: [Math.round(box.left), Math.round(box.top), Math.round(box.right), Math.round(box.bottom)],
            viewport: [window.innerWidth, window.innerHeight],
            at: at ? `${at.tagName}.${typeof (at as HTMLElement).className === 'string' ? (at as HTMLElement).className : ''}` : null,
            name: el.getAttribute('aria-label') ?? (el.textContent ?? '').trim().slice(0, 30),
          };
        });
        if (!placement.inside) problems.push(`${label} ${name}: ${placement.name} outside the window ${JSON.stringify(placement.box)} of ${placement.viewport}`);
        if (!placement.hit) problems.push(`${label} ${name}: ${placement.name} covered by ${placement.at}`);
      }
    }
  }
  expect(problems).toEqual([]);
});

// ---------------------------------------------------------------------------
// 5. Real rendered contrast in light and dark.
// ---------------------------------------------------------------------------

const CONTRAST_SCENES = [
  'amount-known', 'amount-unknown', 'amount-doubt',
  'filed-amount', 'filed-amount-add', 'filed-amount-ask',
  'moneypage', 'moneypage-new', 'moneypage-empty', 'moneypage-year', 'moneypage-paper', 'moneypage-settle',
  'due-desk', 'due-list', 'due-later', 'due-times', 'due-blocked', 'due-none', 'due-editor',
  'qr', 'qr-empty', 'qr-sealed', 'qr-link', 'qr-dropped',
  'update-ask', 'update-available', 'update-downloading', 'update-restart', 'update-offline', 'update-done',
  'update-about-off', 'update-about-on', 'update-about-no-internet', 'about',
  'remove-only', 'remove-no-bin',
];

test('text and controls have readable contrast against the pixels really behind them, light and dark', async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 780 });
  const unexpected: string[] = [];
  for (const theme of THEMES) {
    await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
    for (const name of CONTRAST_SCENES) {
      await scene(page, name, theme);
      if (name === 'remove-only' || name === 'remove-no-bin') {
        await page.locator('.stage [data-remove]').click();
        await page.locator('.remove-card').waitFor();
      }
      const report = await measureTextContrast(page);
      for (const item of report.failures) {
        unexpected.push(`${theme} ${name} ${item.selector}: ${item.ratio}:1 for "${item.text}" ${item.fg} on ${item.bg}`);
      }
      const edges = await measureControlEdges(page);
      for (const item of edges.failures) {
        if (theme === 'light' && name === 'remove-only' && item.selector.includes('remove-do')) continue;
        unexpected.push(`${theme} ${name} ${item.selector} ${item.kind} ${item.side}: ${item.ratio}:1 (${item.color} beside ${item.behind})`);
      }
    }
  }
  expect(unexpected, 'contrast failures').toEqual([]);
});

test('focus, hover and disabled states are measured against their real backgrounds', async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.emulateMedia({ colorScheme: 'light', reducedMotion: 'reduce' });
  const unexpected: string[] = [];

  await scene(page, 'moneypage');
  await page.locator('.mp-line').first().focus();
  let text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`money focus ${item.selector}: ${item.ratio}:1`);
  let edges = await measureControlEdges(page);
  for (const item of edges.failures) unexpected.push(`money focus edge ${item.selector} ${item.side}: ${item.ratio}:1`);
  await page.locator('.mp-line').first().hover();
  text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`money hover ${item.selector}: ${item.ratio}:1`);
  await scene(page, 'moneypage-settle');
  const ask = page.locator('.mp-code').first();
  await ask.focus();
  text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`money ask focus ${item.selector}: ${item.ratio}:1`);
  await ask.hover();
  text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`money ask hover ${item.selector}: ${item.ratio}:1`);

  await scene(page, 'due-list');
  const paid = page.getByRole('button', { name: 'Paid: Northlight power bill' });
  await paid.focus();
  text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`coming focus ${item.selector}: ${item.ratio}:1`);
  await paid.hover();
  text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`coming hover ${item.selector}: ${item.ratio}:1`);

  await scene(page, 'due-times');
  const notices = page.getByRole('switch', { name: 'Show notices on this computer' });
  await notices.focus();
  await page.keyboard.press('Enter');
  await expect(notices).toHaveAttribute('aria-checked', 'true');
  text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`times on ${item.selector}: ${item.ratio}:1`);
  const bills = page.locator('#lead-bills');
  await bills.focus();
  text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`times select ${item.selector}: ${item.ratio}:1`);

  await scene(page, 'update-available');
  const update = page.getByRole('button', { name: 'Update' });
  await update.focus();
  text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`update focus ${item.selector}: ${item.ratio}:1`);
  await update.hover();
  text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`update hover ${item.selector}: ${item.ratio}:1`);

  await scene(page, 'remove-only');
  await page.locator('.stage [data-remove]').click();
  await page.locator('.remove-card').waitFor();
  const keep = page.getByRole('button', { name: 'Keep it' });
  await keep.focus();
  text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`remove keep focus ${item.selector}: ${item.ratio}:1`);
  await keep.hover();
  text = await measureTextContrast(page);
  for (const item of text.failures) unexpected.push(`remove keep hover ${item.selector}: ${item.ratio}:1`);
  const move = page.getByRole('button', { name: /^Move to (Trash|Recycle Bin)$/ });
  await move.hover();
  const moveHover = await measureTextContrast(page);
  for (const item of moveHover.failures) unexpected.push(`remove move hover ${item.selector}: ${item.ratio}:1`);
  await devHold(page, 'remove_file');
  await keep.focus();
  await move.click();
  await expect(page.locator('.remove-card')).toHaveAttribute('aria-busy', 'true');
  const busy = await measureTextContrast(page);
  for (const item of busy.failures) unexpected.push(`remove busy ${item.selector}: ${item.ratio}:1`);
  await devRelease(page, 'remove_file');

  expect(unexpected).toEqual([]);
});

// ---------------------------------------------------------------------------
// 6. High contrast, reduced motion and pictures.
// ---------------------------------------------------------------------------

test('forced colours keep switches, busy controls, progress and chosen rows distinct', async ({ page }, testInfo) => {
  test.skip(!testInfo.project.name.includes('chromium'), 'only Chromium imitates forced colours');
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.emulateMedia({ forcedColors: 'active', reducedMotion: 'reduce', colorScheme: 'light' });
  const system = await page.evaluate(() => {
    const add = (css: string) => {
      const el = document.createElement('div');
      el.style.cssText = `position:absolute;left:-100px;top:-100px;${css}`;
      document.body.appendChild(el);
      return el;
    };
    const a = add('background:Highlight;color:HighlightText;');
    const b = add('border:1px solid CanvasText;color:GrayText;');
    const highlight = getComputedStyle(a).backgroundColor;
    const highlightText = getComputedStyle(a).color;
    const canvasText = getComputedStyle(b).borderTopColor;
    const gray = getComputedStyle(b).color;
    a.remove();
    b.remove();
    return { highlight, highlightText, canvasText, gray };
  });

  await scene(page, 'due-times', 'light');
  const notices = page.getByRole('switch', { name: 'Show notices on this computer' });
  await notices.focus();
  await page.keyboard.press('Enter');
  await expect(notices).toHaveAttribute('aria-checked', 'true');
  const timesSwitch = await page.locator('.times .switch[aria-checked="true"] i').evaluate((el) => {
    const s = getComputedStyle(el);
    return { bg: s.backgroundColor, border: s.borderTopColor, knob: getComputedStyle(el, '::after').backgroundColor, adjust: s.forcedColorAdjust };
  });
  expect(timesSwitch.bg).toBe(system.highlight);
  expect(timesSwitch.border).toBe(system.highlight);
  expect(timesSwitch.knob).toBe(system.highlightText);
  expect(timesSwitch.adjust).toBe('none');
  const timesOff = await page.locator('.times .switch[aria-checked="false"] i').evaluate((el) => {
    const s = getComputedStyle(el);
    return { border: s.borderTopColor, knob: getComputedStyle(el, '::after').backgroundColor };
  });
  expect(timesOff.border).toBe(system.canvasText);
  expect(timesOff.knob).toBe(system.canvasText);

  await scene(page, 'update-about-on', 'light');
  const updSwitch = await page.locator('.upd-about .switch[aria-checked="true"] i').evaluate((el) => {
    const s = getComputedStyle(el);
    return { bg: s.backgroundColor, border: s.borderTopColor, knob: getComputedStyle(el, '::after').backgroundColor };
  });
  expect(updSwitch.bg).toBe(system.highlight);
  expect(updSwitch.border).toBe(system.highlight);
  expect(updSwitch.knob).toBe(system.highlightText);

  await scene(page, 'update-downloading', 'light');
  const line = await page.locator('.upd-line').evaluate((el) => {
    const s = getComputedStyle(el);
    return { bg: s.backgroundColor, outline: s.outlineColor, bar: getComputedStyle(el.querySelector('i')!).backgroundColor };
  });
  expect(line.bg).not.toBe(line.bar);
  expect(line.outline).toBe(system.canvasText);
  expect(line.bar).toBe(system.canvasText);

  await scene(page, 'remove-only', 'light');
  await page.locator('.stage [data-remove]').click();
  await page.locator('.remove-card').waitFor();
  await devHold(page, 'remove_file');
  await page.getByRole('button', { name: /^Move to (Trash|Recycle Bin)$/ }).click();
  await expect(page.locator('.remove-card')).toHaveAttribute('aria-busy', 'true');
  const busy = await page.locator('.remove-acts button').evaluateAll((els) => els.map((el) => {
    const s = getComputedStyle(el);
    return { opacity: s.opacity, color: s.color, border: s.borderTopColor };
  }));
  for (const button of busy) {
    expect(button.opacity).toBe('1');
    expect(button.color).toBe(system.gray);
    expect(button.border).toBe(system.gray);
  }
  await devRelease(page, 'remove_file');

  await scene(page, 'qr-sealed', 'light');
  await page.locator('.qr-row').first().focus();
  const row = await page.locator('.qr-row:focus-visible').evaluate((el) => {
    const s = getComputedStyle(el);
    return { style: s.outlineStyle, width: s.outlineWidth, color: s.outlineColor, background: s.backgroundColor };
  });
  expect(row.style).toBe('dashed');
  expect(row.width).toBe('3px');
  expect(row.color).toBe(system.highlight);
  expect(row.background).toBe('rgb(255, 255, 255)');

  await scene(page, 'moneypage', 'light');
  await page.locator('.mp-line').first().click();
  await page.locator('.mp-line').first().focus();
  await expect(page.locator('.mp-line').first()).toHaveAttribute('aria-pressed', 'true');
  const chosen = await page.locator('.mp-line[aria-pressed="true"]').first().evaluate((el) => {
    const s = getComputedStyle(el);
    return { bg: s.backgroundColor, color: s.color };
  });
  expect(chosen.bg).toBe(system.highlight);
  expect(chosen.color).toBe(system.highlightText);

  await scene(page, 'moneypage-settle', 'light');
  const code = page.locator('.mp-code').first();
  await code.click();
  await expect(code).toHaveAttribute('aria-pressed', 'true');
  const pickedCode = await page.locator('.mp-code[aria-pressed="true"]').first().evaluate((el) => {
    const s = getComputedStyle(el);
    return { bg: s.backgroundColor, color: s.color };
  });
  expect(pickedCode.bg).toBe(system.highlight);
  expect(pickedCode.color).toBe(system.highlightText);

  await scene(page, 'due-list', 'light');
  const dueEdge = await page.locator('.due').first().evaluate((el) => {
    const s = getComputedStyle(el);
    return { border: s.borderLeftColor, width: s.borderLeftWidth };
  });
  expect(dueEdge.border).toBe(system.canvasText);
  expect(parseFloat(dueEdge.width)).toBeGreaterThanOrEqual(1);
});

test('reduced motion leaves no movement on 0.2 screens', async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 780 });
  await page.emulateMedia({ reducedMotion: 'reduce', colorScheme: 'light' });

  await scene(page, 'moneypage-paper', 'light');
  expect(await page.locator('.behind-paper').evaluate((el) => getComputedStyle(el).animationName)).toBe('none');
  await page.keyboard.press('Escape');
  await expect(page.locator('.behind')).toHaveCount(0);

  await scene(page, 'due-list', 'light');
  await page.getByRole('button', { name: 'Paid: Northlight power bill' }).focus();
  await page.keyboard.press('Enter');
  await expect(page.getByText('Marked paid.')).toBeVisible();
  const animations = await page.evaluate(() => getComputedStyle(document.querySelector('.coming')!).animationName);
  expect(animations).toBe('none');
  await page.keyboard.press(`${await modKey(page)}+z`);

  await scene(page, 'update-done', 'light');
  const done = await page.locator('.upd-sheet').evaluate((el) => ({
    animation: getComputedStyle(el).animationName,
    stamp: getComputedStyle(el.querySelector('.stamp')!).animationName,
  }));
  expect(done).toEqual({ animation: 'none', stamp: 'none' });

  await scene(page, 'update-downloading-unsized', 'light');
  expect(await page.locator('.upd-line i').evaluate((el) => getComputedStyle(el).animationName)).toBe('none');

  await scene(page, 'qr-dropped', 'light');
  const sorted = page.getByRole('dialog', { name: /3 screenshots sorted/ });
  await expect(sorted).toBeVisible();
  const stack = await sorted.locator('.qr-stack').first().evaluate((el) => getComputedStyle(el).animationName);
  expect(stack).toBe('none');

  await page.goto('/dev.html?scene=remove-only&theme=light');
  await waitScene(page, 'remove-only');
  await page.locator('.stage [data-remove]').click();
  await page.getByRole('button', { name: /^Move to (Trash|Recycle Bin)$/ }).click();
  await expect(page.locator('.slip.on')).toBeVisible();
  await expect(page.locator('.remove-ghost, .remove-basket')).toHaveCount(0);
});

// ---------------------------------------------------------------------------
// 7. Focus-visible control edges (including focus ring contrast).
// ---------------------------------------------------------------------------

test('focus rings and control borders keep 3:1 in light and dark', async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 780 });
  const issues: string[] = [];
  for (const theme of THEMES) {
    await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
    const checks: [string, string, string][] = [
      ['moneypage', '.mp-line', 'money line focus'],
      ['moneypage-settle', '.mp-code', 'money answer focus'],
      ['due-list', '.due-open', 'coming row focus'],
      ['due-times', '#lead-bills', 'times select focus'],
      ['qr-link', '.qr-row', 'qr row focus'],
      ['update-available', '.upd-link', 'update link focus'],
      ['due-desk', '.deskcal', 'desk calendar focus'],
    ];
    for (const [name, selector, label] of checks) {
      await scene(page, name, theme);
      const target = page.locator(selector).first();
      if (!(await target.count())) {
        // QR link chosen row is only tabbable when chosen: choose it first.
        if (name === 'qr-link') {
          await page.locator('.qr-find').fill('school');
          await page.waitForTimeout(350);
        }
      }
      const chosen = page.locator(selector).first();
      await chosen.focus();
      const report = await measureControlEdges(page);
      const outline = report.measurements.filter((item) => item.selector.includes('.') || item.kind === 'outline');
      const focused = outline.filter((item) => item.kind === 'outline');
      if (!focused.length) issues.push(`${theme} ${label}: no outline measured`);
      for (const item of report.failures) {
        if (item.kind === 'outline') issues.push(`${theme} ${label}: outline ${item.side} ${item.ratio}:1 (${item.color} beside ${item.behind})`);
      }
    }
  }
  expect(issues).toEqual([]);
});
