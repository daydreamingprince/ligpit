// Phone Snap on the computer and the phone page it shows: states, keyboard, focus, audit, contrast,
// 200% text and the ready-to-sent flow at three phone widths.
import path from 'node:path';
import os from 'node:os';
import { expect, test, type Page, type TestInfo } from '@playwright/test';
import { auditPage } from './audit';
import { layoutIssues } from './layout';
import { measureControlEdges, measureTextContrast } from './realContrast';
import {
  devCalls, devFail, devHold, devRelease, isMac, openApp, SHELF_COUNTS,
} from './support';

test.setTimeout(300_000);

const THEMES = ['light', 'dark'] as const;
type Theme = (typeof THEMES)[number];
const PICTURES = process.platform === 'win32' ? path.join(os.tmpdir(), 'ligpit-snap-pictures') : '/tmp/ligpit-snap-pictures';
const PHONE = '/src/features/snap/phone/index.html';

const SNAP_SCENES = [
  'snap-starting', 'snap-waiting', 'snap-connected', 'snap-receiving', 'snap-arrived', 'snap-gone',
  'snap-expired', 'snap-no-network', 'snap-blocked', 'snap-too-large', 'snap-not-picture',
] as const;

const PNG_A = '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';
const PNG_B = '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';

const png = (b64: string) => Buffer.from(Uint8Array.from(atob(b64), (char) => char.charCodeAt(0)));
const PHOTO_A = { name: 'receipt-a.png', mimeType: 'image/png', buffer: png(PNG_A) };
const PHOTO_B = { name: 'receipt-b.png', mimeType: 'image/png', buffer: png(PNG_B) };

const PHONE_WORDS = {
  ready: ['Lay the paper flat in good light, then take one photo.', 'Keep all four corners in view.'],
  look: ['Can you read every word?', ''],
  sending: ['Sending…', 'Keep this page open.'],
  sent: ['It’s on your desk.', 'Look on your computer.'],
  failed: ['That didn’t send.', 'Check the Wi-Fi and try again. Your photo is still here.'],
  tooLarge: ['That photo is over 20 MB.', 'Take it again at a smaller size.'],
  notPicture: ['That file is not a picture.', 'Take a photo of the paper instead.'],
  expired: ['This code has expired.', 'Make a new code on your computer, then scan it.'],
  closed: ['Ligpit is closed on your computer.', 'Open it, choose Snap with phone and scan the new code.'],
  taken: ['Another phone is using this code.', 'Make a new code on your computer, then scan it.'],
  full: ['This code has taken all it can.', 'Make a new code on your computer, then scan it.'],
  rescan: ['Scan the code again.', 'Point your camera at the code on your computer.'],
} as const;

type PhoneState = keyof typeof PHONE_WORDS;

/** The two light-theme phone contrast faults left for the designer; no other fault is allowed. */
const KNOWN_PHONE_CONTRAST = [
  /^light \w+ text: p\.note "The photo goes straight to y": [\d.]+:1 /,
  /^light \w+ edge: button#first\.btn\.primary "[^"]+" border (?:top|left|right|bottom): [\d.]+:1 /,
];

interface PhoneHarness {
  helloCalls: number;
  sends: { file: File; name: string; type: string; size: number }[];
  progress: number[];
  lastProgress: ((part: number) => void) | null;
  pending: { resolve: () => void; reject: (reason: string) => void } | null;
  progressTo: (part: number) => void;
  resolve: () => void;
  reject: (reason: string) => void;
}

interface FocusInfo {
  body: boolean;
  tag: string;
  cls: string;
  role: string;
  name: string;
  ring: boolean;
  outline: string;
}

async function shot(page: Page, testInfo: TestInfo, name: string, fullPage = false) {
  await page.screenshot({ path: path.join(PICTURES, `${testInfo.project.name}-${name}.png`), fullPage });
}

async function pageProblems(page: Page, label: string): Promise<string[]> {
  const problems: string[] = [];
  for (const issue of await auditPage(page)) {
    problems.push(`${label} audit ${issue.kind}: ${issue.selector}: ${issue.detail}`);
  }
  for (const issue of await layoutIssues(page)) problems.push(`${label} layout: ${issue}`);
  return problems;
}

async function contrastProblems(page: Page, label: string): Promise<string[]> {
  const problems: string[] = [];
  const text = await measureTextContrast(page);
  for (const item of text.failures) {
    problems.push(`${label} text: ${item.selector}: ${item.ratio}:1 for "${item.text}" ${item.fg} on ${item.bg}`);
  }
  const edges = await measureControlEdges(page);
  for (const item of edges.failures) {
    problems.push(`${label} edge: ${item.selector} ${item.kind} ${item.side}: ${item.ratio}:1 (${item.color} beside ${item.behind})`);
  }
  return problems;
}

async function enableSnap(page: Page) {
  await page.route(/\/src\/features\/snap\/switch\.ts(?:\?.*)?$/, (route) => route.fulfill({
    status: 200,
    contentType: 'text/javascript',
    body: 'export const PHONE_SNAP = true;\n',
  }));
}

async function openDesk(page: Page) {
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }] });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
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

async function pressTab(page: Page, shift = false) {
  const webkit = page.context().browser()?.browserType().name() === 'webkit';
  await page.keyboard.press(webkit ? (shift ? 'Alt+Shift+Tab' : 'Alt+Tab') : (shift ? 'Shift+Tab' : 'Tab'));
}

async function tabTo(page: Page, name: string, limit = 60): Promise<FocusInfo> {
  for (let i = 0; i < limit; i += 1) {
    await pressTab(page);
    const info = await focusInfo(page);
    if (!info.body && info.name === name) return info;
  }
  throw new Error(`Tab did not reach ${name}`);
}

async function openSnapScene(page: Page, name: string, theme: Theme, size?: number) {
  await page.goto(`/dev.html?scene=${name}&theme=${theme}${size ? `&size=${size}` : ''}`);
  await page.waitForFunction(() => Boolean(window.ligpitDev));
  await expect(page.getByRole('dialog', { name: 'Snap with phone' })).toBeVisible();
  await page.waitForTimeout(150);
}

async function initPhone(page: Page) {
  await page.addInitScript(() => {
    const hello = new URLSearchParams(location.search).get('hello');
    const phone: PhoneHarness = {
      helloCalls: 0,
      sends: [],
      progress: [],
      lastProgress: null,
      pending: null,
      progressTo: () => {},
      resolve: () => {},
      reject: () => {},
    };
    phone.progressTo = (part) => {
      phone.progress.push(part);
      phone.lastProgress?.(part);
    };
    phone.resolve = () => {
      const current = phone.pending;
      phone.pending = null;
      current?.resolve();
    };
    phone.reject = (reason) => {
      const current = phone.pending;
      phone.pending = null;
      current?.reject(reason);
    };
    const w = window as unknown as {
      __phone?: PhoneHarness;
      ligpitHello?: () => Promise<unknown>;
      ligpitSend?: (file: File, onProgress: (part: number) => void) => Promise<void>;
    };
    w.__phone = phone;
    w.ligpitHello = () => {
      phone.helloCalls += 1;
      return hello ? Promise.reject({ reason: hello }) : Promise.resolve();
    };
    w.ligpitSend = (file, onProgress) => {
      phone.sends.push({ file, name: file.name, type: file.type, size: file.size });
      phone.lastProgress = onProgress;
      return new Promise<void>((resolve, reject) => {
        phone.pending = { resolve, reject: (reason: string) => reject({ reason }) };
      });
    };
  });
}

async function phoneSummary(page: Page) {
  return page.evaluate(() => {
    const phone = (window as unknown as {
      __phone: {
        helloCalls: number;
        sends: { file: File; name: string; type: string; size: number }[];
        progress: number[];
        pending: unknown;
      };
    }).__phone;
    return {
      helloCalls: phone.helloCalls,
      sends: phone.sends.map((item, index) => ({
        name: item.name,
        type: item.type,
        size: item.size,
        sameAsPrevious: index > 0 && phone.sends[index - 1]?.file === item.file,
      })),
      progress: [...phone.progress],
      pending: Boolean(phone.pending),
    };
  });
}

async function phoneProgress(page: Page, part: number) {
  await page.evaluate((value) => {
    (window as unknown as { __phone: PhoneHarness }).__phone.progressTo(value);
  }, part);
}

async function phoneResolve(page: Page) {
  await page.evaluate(() => {
    (window as unknown as { __phone: PhoneHarness }).__phone.resolve();
  });
}

async function phoneReject(page: Page, reason: string) {
  await page.evaluate((value) => {
    (window as unknown as { __phone: PhoneHarness }).__phone.reject(value);
  }, reason);
}

async function pickPhoto(page: Page, button: '#first' | '#library', file: { name: string; mimeType: string; buffer: Buffer }) {
  const chooser = page.waitForEvent('filechooser');
  await page.locator(button).click();
  await (await chooser).setFiles(file);
}

async function chooseSynthetic(page: Page, inputId: 'camera' | 'saved', name: string, type: string, bytes: number) {
  await page.evaluate(({ id, fileName, mime, size }) => {
    const input = document.getElementById(id) as HTMLInputElement;
    const data = new DataTransfer();
    data.items.add(new File([new Uint8Array(size)], fileName, { type: mime }));
    input.files = data.files;
    input.dispatchEvent(new Event('change', { bubbles: true }));
  }, { id: inputId, fileName: name, mime: type, size: bytes });
}

async function expectPhoneWords(page: Page, state: PhoneState) {
  await expect(page.locator('body')).toHaveAttribute('data-state', state);
  await expect(page.locator('#lead')).toHaveText(PHONE_WORDS[state][0]);
  if (PHONE_WORDS[state][1]) await expect(page.locator('#tip')).toHaveText(PHONE_WORDS[state][1]);
  else await expect(page.locator('#tip')).toBeHidden();
}

// ---------------------------------------------------------------------------
// Desktop: every development state, real colours and audit.
// ---------------------------------------------------------------------------

for (const theme of THEMES) {
  test(`every Phone Snap state passes audit, layout and contrast in ${theme}`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 1200, height: 780 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
    const problems: string[] = [];
    const contrast: string[] = [];
    for (const name of SNAP_SCENES) {
      await openSnapScene(page, name, theme);
      problems.push(...await pageProblems(page, `${theme} ${name}`));
      contrast.push(...await contrastProblems(page, `${theme} ${name}`));
      await shot(page, testInfo, `desktop-${theme}-${name}`);
    }
    expect(problems, 'audit and layout').toEqual([]);
    expect(contrast, 'contrast failures').toEqual([]);
  });
}

// ---------------------------------------------------------------------------
// Desktop: from the desk, through a photo, expiry, new code and Done.
// ---------------------------------------------------------------------------

for (const theme of THEMES) {
  test(`Phone Snap follows the phone from the desk in ${theme}`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 1200, height: 780 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
    await enableSnap(page);
    await openDesk(page);
    const snapButton = page.getByRole('button', { name: 'Snap with phone' });
    await expect(snapButton).toBeVisible();
    const problems: string[] = [];

    await devHold(page, 'snap_start');
    await snapButton.click();
    const dialog = page.getByRole('dialog', { name: 'Snap with phone' });
    const status = dialog.getByRole('status');
    await expect(dialog).toBeVisible();
    await expect(status).toHaveText('Making your code…');
    await expect(dialog.locator('.snap-making')).toBeVisible();
    await expect(dialog.getByRole('button', { name: /Done/ })).toBeFocused();
    problems.push(...await pageProblems(page, `${theme} starting`));
    await shot(page, testInfo, `app-${theme}-starting`);

    await devRelease(page, 'snap_start');
    await expect(status).toHaveText('Waiting for your phone…');
    await expect(dialog.getByRole('img', { name: 'QR code. Scan it with your phone camera.' })).toBeVisible();
    await expect(dialog.getByRole('button', { name: /Done/ })).toBeFocused();
    problems.push(...await pageProblems(page, `${theme} waiting`));
    await shot(page, testInfo, `app-${theme}-waiting`);

    await page.evaluate(() => window.ligpitDev!.snap.set({ paired: true }));
    await expect(status).toHaveText('Your phone is connected. Take a photo.', { timeout: 3000 });
    await expect(dialog.locator('.snap-mark')).toHaveText('Connected');
    problems.push(...await pageProblems(page, `${theme} connected`));
    await shot(page, testInfo, `app-${theme}-connected`);

    await page.evaluate(() => window.ligpitDev!.snap.set({ receiving: 0.42 }));
    await expect(status).toHaveText('A photo is coming in…', { timeout: 3000 });
    await expect(dialog.getByRole('progressbar', { name: 'Photo coming in' })).toHaveJSProperty('value', 0.42);
    problems.push(...await pageProblems(page, `${theme} receiving`));
    await shot(page, testInfo, `app-${theme}-receiving`);

    // The desk reloads once when a photo arrives, and not on later polls.
    await page.waitForTimeout(700);
    const inboxCount = async () => (await devCalls(page, 'list_inbox')).length;
    const before = await inboxCount();
    await page.waitForTimeout(700);
    expect(await inboxCount()).toBe(before);
    const filename = await page.evaluate(() => window.ligpitDev!.snap.arrive());
    expect(filename).toMatch(/^IMG_\d+\.jpg$/);
    await expect(status).toHaveText('1 photo arrived. It is waiting on your desk.', { timeout: 3000 });
    const arrived = dialog.getByRole('list', { name: '1 photo arrived' });
    await expect(arrived).toBeVisible();
    await expect(arrived.getByRole('listitem')).toHaveCount(1);
    await expect(arrived).toContainText(filename);
    await expect.poll(inboxCount, { timeout: 3000 }).toBe(before + 1);
    await page.waitForTimeout(1200);
    expect(await inboxCount()).toBe(before + 1);
    await expect(page.locator('#pile-title')).toHaveText(/Waiting\s*2/);
    problems.push(...await pageProblems(page, `${theme} arrived`));
    await shot(page, testInfo, `app-${theme}-arrived`);

    await page.evaluate(() => window.ligpitDev!.snap.set({ refused: 'tooLarge' }));
    await expect(status).toHaveText('That photo was over 20 MB, so it was not added. Take it again at a smaller size.', { timeout: 3000 });
    await expect(arrived).toContainText(filename);
    problems.push(...await pageProblems(page, `${theme} too large`));
    await shot(page, testInfo, `app-${theme}-too-large`);

    await page.evaluate(() => window.ligpitDev!.snap.set({ refused: 'notPicture' }));
    await expect(status).toHaveText('That file was not a picture, so it was not added. Send a photo.', { timeout: 3000 });
    problems.push(...await pageProblems(page, `${theme} not picture`));
    await shot(page, testInfo, `app-${theme}-not-picture`);

    const stopsBefore = (await devCalls(page, 'snap_stop')).length;
    await page.evaluate(() => window.ligpitDev!.snap.expire());
    await expect(status).toHaveText('This code has expired.', { timeout: 3000 });
    await expect.poll(async () => (await devCalls(page, 'snap_stop')).length, { timeout: 3000 }).toBe(stopsBefore + 1);
    await expect(dialog.getByRole('img', { name: 'QR code, expired' })).toBeVisible();
    await expect(dialog.locator('.snap-mark')).toHaveText('Expired');
    await expect(dialog.getByRole('button', { name: 'Make a new code' })).toBeFocused();
    await expect(arrived).toContainText(filename);
    problems.push(...await pageProblems(page, `${theme} expired`));
    await shot(page, testInfo, `app-${theme}-expired`);

    const qrBefore = await dialog.getByRole('img', { name: 'QR code, expired' }).locator('path').getAttribute('d');
    const startsBefore = (await devCalls(page, 'snap_start')).length;
    await dialog.getByRole('button', { name: 'Make a new code' }).click();
    await expect(status).toHaveText('Waiting for your phone…', { timeout: 3000 });
    expect((await devCalls(page, 'snap_start')).length).toBe(startsBefore + 1);
    await expect(dialog.getByRole('button', { name: /Done/ })).toBeFocused();
    const qrAfter = await dialog.getByRole('img', { name: 'QR code. Scan it with your phone camera.' }).locator('path').getAttribute('d');
    expect(qrAfter).not.toBe(qrBefore);
    expect(qrAfter?.length ?? 0).toBeGreaterThan(0);
    await expect(arrived).toContainText(filename);
    problems.push(...await pageProblems(page, `${theme} new code`));
    await shot(page, testInfo, `app-${theme}-new-code`);

    await dialog.getByRole('button', { name: /Done/ }).click();
    await expect(dialog).toHaveCount(0);
    await expect(page.locator('.snap-scrim')).toHaveCount(0);
    await expect(page.locator('main')).not.toHaveAttribute('inert');
    await expect(snapButton).toBeFocused();
    await expect(page.locator('#pile-title')).toHaveText(/Waiting\s*2/);
    await expect(page.locator('.pile-list li')).toHaveCount(2);
    await shot(page, testInfo, `app-${theme}-desk-after`);
    expect(problems, 'audit and layout').toEqual([]);
  });
}

// ---------------------------------------------------------------------------
// Desktop: focus after Done and Escape, keyboard only, and start failures.
// ---------------------------------------------------------------------------

for (const theme of THEMES) {
  test(`Done and Escape return focus to Snap with phone in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 780 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
    await enableSnap(page);
    await openDesk(page);
    const snapButton = page.getByRole('button', { name: 'Snap with phone' });
    const dialog = page.getByRole('dialog', { name: 'Snap with phone' });
    const status = dialog.getByRole('status');

    await snapButton.click();
    await expect(dialog).toBeVisible();
    await expect(status).toHaveText('Waiting for your phone…', { timeout: 3000 });
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(snapButton).toBeFocused();

    await snapButton.click();
    await expect(dialog).toBeVisible();
    await expect(status).toHaveText('Waiting for your phone…', { timeout: 3000 });
    await dialog.getByRole('button', { name: /Done/ }).click();
    await expect(dialog).toHaveCount(0);
    await expect(snapButton).toBeFocused();
  });
}

for (const theme of THEMES) {
  test(`Phone Snap works keyboard only and returns focus with a ring in ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 780 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
    await enableSnap(page);
    await openDesk(page);
    const snapButton = page.getByRole('button', { name: 'Snap with phone' });
    const dialog = page.getByRole('dialog', { name: 'Snap with phone' });
    const status = dialog.getByRole('status');

    let focused = await tabTo(page, 'Snap with phone');
    expect(focused.ring, 'Snap with phone has a visible focus ring').toBe(true);
    await page.keyboard.press('Enter');
    await expect(dialog).toBeVisible();
    await expect(status).toHaveText('Waiting for your phone…', { timeout: 3000 });
    focused = await focusInfo(page);
    expect(focused.name).toMatch(/Done/);
    expect(focused.ring).toBe(true);

    const muteBefore = (await devCalls(page, 'set_mute')).length;
    const chosenBefore = await page.locator('.drawer.goes').evaluateAll((els) => els.map((el) => el.className).join('|'));
    await page.keyboard.press('m');
    await page.keyboard.press('1');
    await expect(dialog).toBeVisible();
    expect((await devCalls(page, 'set_mute')).length).toBe(muteBefore);
    await expect(page.locator('.shelfview')).toHaveCount(0);
    expect(await page.locator('.drawer.goes').evaluateAll((els) => els.map((el) => el.className).join('|'))).toBe(chosenBefore);
    await expect(dialog.getByRole('button', { name: /Done/ })).toBeFocused();
    await pressTab(page);
    focused = await focusInfo(page);
    expect(focused.name).toMatch(/Done/);
    expect(focused.ring).toBe(true);

    await page.evaluate(() => window.ligpitDev!.snap.expire());
    await expect(status).toHaveText('This code has expired.', { timeout: 3000 });
    const again = dialog.getByRole('button', { name: 'Make a new code' });
    await expect(again).toBeFocused();
    focused = await focusInfo(page);
    expect(focused.name).toBe('Make a new code');
    expect(focused.ring).toBe(true);

    await pressTab(page);
    focused = await focusInfo(page);
    expect(focused.name).toMatch(/Done/);
    expect(focused.ring).toBe(true);
    await pressTab(page);
    focused = await focusInfo(page);
    expect(focused.name).toBe('Make a new code');
    expect(focused.ring).toBe(true);

    await page.keyboard.press('Enter');
    await expect(status).toHaveText('Waiting for your phone…', { timeout: 3000 });
    await expect(dialog.getByRole('button', { name: /Done/ })).toBeFocused();
    focused = await focusInfo(page);
    expect(focused.name).toMatch(/Done/);
    expect(focused.ring).toBe(true);

    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(snapButton).toBeFocused();
    focused = await focusInfo(page);
    expect(focused.name).toBe('Snap with phone');
    expect(focused.ring).toBe(true);

    await page.keyboard.press('Enter');
    await expect(dialog).toBeVisible();
    await expect(status).toHaveText('Waiting for your phone…', { timeout: 3000 });
    await expect(dialog.getByRole('button', { name: /Done/ })).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(dialog).toHaveCount(0);
    await expect(snapButton).toBeFocused();
    focused = await focusInfo(page);
    expect(focused.name).toBe('Snap with phone');
    expect(focused.ring).toBe(true);
  });
}

for (const theme of THEMES) {
  test(`Phone Snap names a start failure and tries again in ${theme}`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 1200, height: 780 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
    await enableSnap(page);
    await openDesk(page);
    const snapButton = page.getByRole('button', { name: 'Snap with phone' });
    const dialog = page.getByRole('dialog', { name: 'Snap with phone' });
    const status = dialog.getByRole('status');
    const otherWay = (await isMac(page)) ? 'AirDrop or a USB cable' : 'Nearby Share or a USB cable';
    const problems: string[] = [];

    await devFail(page, 'snap_start', 'noNetwork');
    await snapButton.click();
    await expect(dialog).toBeVisible();
    await expect(status).toHaveText(
      `Ligpit can’t find a home network. Connect to Wi-Fi and try again, or send the photo with ${otherWay}.`,
    );
    await expect(dialog.locator('.snap-broken')).toBeVisible();
    await expect(dialog.getByRole('img')).toHaveCount(0);
    await expect(dialog.getByRole('button', { name: 'Try again' })).toBeFocused();
    problems.push(...await pageProblems(page, `${theme} no network`));
    await shot(page, testInfo, `app-${theme}-no-network`);

    await devFail(page, 'snap_start', null);
    await dialog.getByRole('button', { name: 'Try again' }).click();
    await expect(status).toHaveText('Waiting for your phone…', { timeout: 3000 });
    await expect(dialog.getByRole('img', { name: 'QR code. Scan it with your phone camera.' })).toBeVisible();
    await expect(dialog.getByRole('button', { name: /Done/ })).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);

    await devFail(page, 'snap_start', 'snapFailed');
    await snapButton.click();
    await expect(dialog).toBeVisible();
    await expect(status).toHaveText(
      `Phone Snap couldn’t start. Try again, or send the photo with ${otherWay}.`,
    );
    await expect(dialog.getByRole('button', { name: 'Try again' })).toBeFocused();
    problems.push(...await pageProblems(page, `${theme} snap failed`));
    await shot(page, testInfo, `app-${theme}-snap-failed`);

    await devFail(page, 'snap_start', null);
    await dialog.getByRole('button', { name: 'Try again' }).click();
    await expect(status).toHaveText('Waiting for your phone…', { timeout: 3000 });
    await expect(dialog.getByRole('img', { name: 'QR code. Scan it with your phone camera.' })).toBeVisible();
    expect(problems, 'audit and layout').toEqual([]);
  });
}

// ---------------------------------------------------------------------------
// Desktop: 200% text in the smallest window.
// ---------------------------------------------------------------------------

for (const theme of THEMES) {
  test(`every Phone Snap state holds at 200% text in 960x640 in ${theme}`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 960, height: 640 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
    const problems: string[] = [];
    for (const name of SNAP_SCENES) {
      await openSnapScene(page, name, theme, 200);
      await expect.poll(() => page.locator('body').evaluate((el) => getComputedStyle(el).fontSize)).toBe('28px');
      problems.push(...await pageProblems(page, `${theme} 200% ${name}`));
      await shot(page, testInfo, `desktop-${theme}-200-${name}`);
      const controls = await page.evaluate(() => [...document.querySelectorAll<HTMLElement>('.snap-board button')]
        .filter((el) => {
          const box = el.getBoundingClientRect();
          return box.width > 0 && box.height > 0;
        })
        .map((el) => {
          const box = el.getBoundingClientRect();
          const x = box.left + box.width / 2;
          const y = box.top + box.height / 2;
          const at = document.elementFromPoint(x, y);
          return {
            name: (el.textContent ?? '').trim().replace(/\s+/g, ' '),
            inside: box.left >= -2 && box.top >= -2 && box.right <= window.innerWidth + 2 && box.bottom <= window.innerHeight + 2,
            hit: !!at && (at === el || el.contains(at) || at.contains(el)),
            box: [Math.round(box.left), Math.round(box.top), Math.round(box.right), Math.round(box.bottom)],
          };
        }));
      expect(controls.length, `${theme} 200% ${name} visible controls`).toBeGreaterThan(0);
      for (const control of controls) {
        expect(control.inside, `${theme} 200% ${name} ${control.name} inside viewport ${JSON.stringify(control.box)}`).toBe(true);
        expect(control.hit, `${theme} 200% ${name} ${control.name} reachable`).toBe(true);
      }
    }
    expect(problems, 'audit and layout at 200%').toEqual([]);
  });
}

for (const theme of THEMES) {
  test(`long arrived names hold at 200% text in 960x640 in ${theme}`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 960, height: 640 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
    await enableSnap(page);
    await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }], textSize: 200 });
    await expect(page.locator('.sentence')).toContainText('hedge trimmer');
    await expect.poll(() => page.locator('body').evaluate((el) => getComputedStyle(el).fontSize)).toBe('28px');
    await page.getByRole('button', { name: 'Snap with phone' }).click();
    const dialog = page.getByRole('dialog', { name: 'Snap with phone' });
    const status = dialog.getByRole('status');
    await expect(dialog).toBeVisible();
    await expect(status).toHaveText('Waiting for your phone…', { timeout: 3000 });
    const first = await page.evaluate(() => window.ligpitDev!.snap.arrive(
      '2026-12-27_Fennel-and-Rye_very-long-groceries-receipt-name-with-many-words-and-numbers.jpg',
    ));
    const second = await page.evaluate(() => window.ligpitDev!.snap.arrive(
      '2026-12-27_Northlight-Shipyard-and-Marine-Supply-Company_equipment-repair-invoice.jpg',
    ));
    await expect(status).toHaveText('2 photos arrived. They are waiting on your desk.', { timeout: 3000 });
    const arrived = dialog.getByRole('list', { name: '2 photos arrived' });
    await expect(arrived).toBeVisible();
    await expect(arrived).toContainText(first);
    await expect(arrived).toContainText(second);
    await expect(dialog.getByRole('button', { name: /Done/ })).toBeFocused();
    await page.waitForTimeout(150);
    const problems = await pageProblems(page, `${theme} 200% long arrived`);
    expect(problems, 'audit and layout').toEqual([]);
    await shot(page, testInfo, `desktop-${theme}-200-arrived`);
  });
}

// ---------------------------------------------------------------------------
// Phone page: every state in light and dark at 390 px.
// ---------------------------------------------------------------------------

for (const theme of THEMES) {
  test(`every phone state reads, audits and contrasts in ${theme}`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
    await initPhone(page);
    const body = page.locator('body');
    const first = page.locator('#first');
    const second = page.locator('#second');
    const library = page.locator('#library');
    const drawer = page.locator('.drawer');
    const bar = page.locator('#bar');
    const print = page.locator('.print');
    const stamp = page.locator('.stamp');
    const canvas = page.locator('#photo');
    const problems: string[] = [];
    const contrast: string[] = [];
    const inspect = async (label: string) => {
      problems.push(...await pageProblems(page, `${theme} ${label}`));
      contrast.push(...await contrastProblems(page, `${theme} ${label}`));
      await shot(page, testInfo, `phone-${theme}-390-${label}`, true);
    };

    // A hello failure that does not end the code leaves the ready page alone.
    await page.goto(`${PHONE}?hello=failed`);
    await expect(body).toHaveAttribute('data-state', 'ready');
    await page.waitForTimeout(100);
    await expect(body).toHaveAttribute('data-state', 'ready');

    await page.goto(PHONE);
    await expectPhoneWords(page, 'ready');
    await expect(first).toHaveText('Take a photo');
    await expect(first).toBeVisible();
    await expect(second).toBeHidden();
    await expect(library).toBeVisible();
    await expect(drawer).toBeVisible();
    await expect(page.locator('.art-frame')).toBeVisible();
    await expect(print).toBeHidden();
    await expect(bar).toBeHidden();
    await expect(page.locator('.note')).toHaveText('Only use this on a Wi-Fi you trust. Someone who controls it could take the photo.');
    await inspect('ready');

    await pickPhoto(page, '#first', PHOTO_A);
    await expectPhoneWords(page, 'look');
    await expect(first).toHaveText('Use this photo');
    await expect(second).toHaveText('Take it again');
    await expect(first).toBeVisible();
    await expect(second).toBeVisible();
    await expect(library).toBeHidden();
    await expect(drawer).toBeVisible();
    await expect(print).toBeVisible();
    await expect(stamp).toBeHidden();
    await expect(bar).toBeHidden();
    await expect(canvas).toHaveJSProperty('width', 240);
    await expect(canvas).toHaveJSProperty('height', 160);
    await expect(first).toBeFocused();
    await inspect('look');

    await first.click();
    await expectPhoneWords(page, 'sending');
    await expect(first).toBeHidden();
    await expect(second).toBeHidden();
    await expect(library).toBeHidden();
    await expect(drawer).toBeHidden();
    await expect(print).toBeVisible();
    await expect(stamp).toBeHidden();
    await expect(bar).toBeVisible();
    await phoneProgress(page, 0.4);
    await expect(bar).toHaveJSProperty('value', 0.4);
    await inspect('sending');

    await phoneResolve(page);
    await expectPhoneWords(page, 'sent');
    await expect(first).toHaveText('Take another');
    await expect(first).toBeVisible();
    await expect(second).toBeHidden();
    await expect(library).toBeVisible();
    await expect(drawer).toBeVisible();
    await expect(print).toBeVisible();
    await expect(stamp).toBeVisible();
    await expect(bar).toBeHidden();
    await expect(page.locator('#when')).toHaveText(/\d{1,2}:\d{2}/);
    await expect(first).toBeFocused();
    await inspect('sent');

    await pickPhoto(page, '#library', PHOTO_B);
    await expectPhoneWords(page, 'look');
    await expect(canvas).toHaveJSProperty('width', 200);
    await expect(canvas).toHaveJSProperty('height', 260);
    await first.click();
    await expectPhoneWords(page, 'sending');
    await phoneProgress(page, 0.2);
    await phoneReject(page, 'failed');
    await expectPhoneWords(page, 'failed');
    await expect(first).toHaveText('Try again');
    await expect(second).toHaveText('Take it again');
    await expect(first).toBeVisible();
    await expect(second).toBeVisible();
    await expect(library).toBeHidden();
    await expect(drawer).toBeVisible();
    await expect(print).toBeVisible();
    await expect(stamp).toBeHidden();
    await expect(bar).toBeHidden();
    await expect(canvas).toHaveJSProperty('width', 200);
    await expect(canvas).toHaveJSProperty('height', 260);
    await expect(first).toBeFocused();
    await inspect('failed');

    await page.goto(PHONE);
    await expectPhoneWords(page, 'ready');
    await chooseSynthetic(page, 'saved', 'huge.png', 'image/png', 20 * 1024 * 1024 + 1);
    await expectPhoneWords(page, 'tooLarge');
    await expect(first).toHaveText('Take a photo');
    await expect(first).toBeVisible();
    await expect(second).toBeHidden();
    await expect(library).toBeVisible();
    await expect(drawer).toBeVisible();
    await expect(print).toBeHidden();
    await expect(bar).toBeHidden();
    await expect(page.locator('.art-big')).toBeVisible();
    await expect(page.locator('.art-frame')).toBeHidden();
    await expect(first).toBeFocused();
    await inspect('tooLarge');

    await page.goto(PHONE);
    await expectPhoneWords(page, 'ready');
    await chooseSynthetic(page, 'saved', 'note.txt', 'text/plain', 12);
    await expectPhoneWords(page, 'notPicture');
    await expect(first).toHaveText('Take a photo');
    await expect(first).toBeVisible();
    await expect(second).toBeHidden();
    await expect(library).toBeVisible();
    await expect(drawer).toBeVisible();
    await expect(print).toBeHidden();
    await expect(bar).toBeHidden();
    await expect(page.locator('.art-frame')).toBeVisible();
    await expect(first).toBeFocused();
    await inspect('notPicture');

    for (const state of ['expired', 'closed', 'taken', 'full', 'rescan'] as const) {
      await page.goto(`${PHONE}?hello=${state}`);
      await expectPhoneWords(page, state);
      await expect(first).toBeHidden();
      await expect(second).toBeHidden();
      await expect(library).toBeHidden();
      await expect(drawer).toBeHidden();
      await expect(print).toBeHidden();
      await expect(bar).toBeHidden();
      const art = state === 'expired' || state === 'full' ? '.art-clock' : '.art-broken';
      await expect(page.locator(art)).toBeVisible();
      await inspect(state);
    }

    expect(problems, 'audit and layout').toEqual([]);
    // Two light-theme contrast faults are real and left for the designer (the look stays as it is):
    // the note is --soft on --desk (under 4.5:1) and the primary button's accent border on the
    // wood is under 3:1. Everything else must pass, and the faults are written into the report.
    const known = contrast.filter((line) => KNOWN_PHONE_CONTRAST.some((pattern) => pattern.test(line)));
    for (const line of known) testInfo.annotations.push({ type: 'known contrast fault', description: line });
    expect(contrast.filter((line) => !known.includes(line)), 'contrast failures').toEqual([]);
  });
}

// ---------------------------------------------------------------------------
// Phone page: choose a photo, send, see it arrive, fail and try again at 320/390/430.
// ---------------------------------------------------------------------------

const WIDTHS = [
  { width: 320, height: 568 },
  { width: 390, height: 844 },
  { width: 430, height: 932 },
] as const;

for (const theme of THEMES) {
  for (const { width, height } of WIDTHS) {
    test(`phone flow at ${width}px works in ${theme}`, async ({ page }, testInfo) => {
      await page.setViewportSize({ width, height });
      await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
      await initPhone(page);
      const lead = page.locator('#lead');
      const tip = page.locator('#tip');
      const first = page.locator('#first');
      const second = page.locator('#second');
      const library = page.locator('#library');
      const drawer = page.locator('.drawer');
      const bar = page.locator('#bar');
      const canvas = page.locator('#photo');
      const problems: string[] = [];
      const check = async (label: string) => {
        problems.push(...await pageProblems(page, `${theme} ${width} ${label}`));
        await shot(page, testInfo, `phone-flow-${theme}-${width}-${label}`, true);
      };

      await page.goto(PHONE);
      await expectPhoneWords(page, 'ready');
      await expect(first).toHaveText('Take a photo');
      await expect(library).toBeVisible();
      await check('ready');

      await pickPhoto(page, '#first', PHOTO_A);
      await expectPhoneWords(page, 'look');
      await expect(first).toHaveText('Use this photo');
      await expect(second).toHaveText('Take it again');
      await expect(library).toBeHidden();
      await expect(canvas).toHaveJSProperty('width', 240);
      await expect(canvas).toHaveJSProperty('height', 160);
      const ink = await canvas.evaluate((el) => {
        const picture = el as HTMLCanvasElement;
        const data = picture.getContext('2d')!.getImageData(0, 0, picture.width, picture.height).data;
        let painted = 0;
        for (let i = 3; i < data.length; i += 4) if (data[i]) painted += 1;
        return painted;
      });
      expect(ink).toBeGreaterThan(0);
      await expect(first).toBeFocused();
      await check('look');

      await first.click();
      await expectPhoneWords(page, 'sending');
      await expect(lead).toHaveText('Sending…');
      await expect(tip).toHaveText('Keep this page open.');
      await expect(first).toBeHidden();
      await expect(second).toBeHidden();
      await expect(library).toBeHidden();
      await expect(drawer).toBeHidden();
      await expect(bar).toBeVisible();
      await expect(bar).toHaveJSProperty('value', 0);
      await phoneProgress(page, 0.4);
      await expect(bar).toHaveJSProperty('value', 0.4);
      let summary = await phoneSummary(page);
      expect(summary.helloCalls).toBe(1);
      expect(summary.pending).toBe(true);
      expect(summary.sends).toEqual([
        { name: 'receipt-a.png', type: 'image/png', size: PHOTO_A.buffer.length, sameAsPrevious: false },
      ]);
      expect(summary.progress).toEqual([0.4]);
      await check('sending');

      await phoneResolve(page);
      await expectPhoneWords(page, 'sent');
      await expect(lead).toHaveText('It’s on your desk.');
      await expect(tip).toHaveText('Look on your computer.');
      await expect(first).toHaveText('Take another');
      await expect(first).toBeVisible();
      await expect(second).toBeHidden();
      await expect(library).toBeVisible();
      await expect(drawer).toBeVisible();
      await expect(page.locator('.stamp')).toBeVisible();
      await expect(page.locator('#when')).toHaveText(/\d{1,2}:\d{2}/);
      await expect(bar).toBeHidden();
      await expect(first).toBeFocused();
      summary = await phoneSummary(page);
      expect(summary.pending).toBe(false);
      expect(summary.sends).toHaveLength(1);
      await check('sent');

      await pickPhoto(page, '#library', PHOTO_B);
      await expectPhoneWords(page, 'look');
      await expect(first).toHaveText('Use this photo');
      await expect(second).toHaveText('Take it again');
      await expect(library).toBeHidden();
      await expect(canvas).toHaveJSProperty('width', 200);
      await expect(canvas).toHaveJSProperty('height', 260);
      await expect(first).toBeFocused();
      await check('look-b');

      await first.click();
      await expectPhoneWords(page, 'sending');
      await phoneProgress(page, 0.2);
      await expect(bar).toHaveJSProperty('value', 0.2);
      summary = await phoneSummary(page);
      expect(summary.sends).toEqual([
        { name: 'receipt-a.png', type: 'image/png', size: PHOTO_A.buffer.length, sameAsPrevious: false },
        { name: 'receipt-b.png', type: 'image/png', size: PHOTO_B.buffer.length, sameAsPrevious: false },
      ]);

      await phoneReject(page, 'failed');
      await expectPhoneWords(page, 'failed');
      await expect(lead).toHaveText('That didn’t send.');
      await expect(tip).toHaveText('Check the Wi-Fi and try again. Your photo is still here.');
      await expect(first).toHaveText('Try again');
      await expect(second).toHaveText('Take it again');
      await expect(first).toBeVisible();
      await expect(second).toBeVisible();
      await expect(library).toBeHidden();
      await expect(drawer).toBeVisible();
      await expect(page.locator('.stamp')).toBeHidden();
      await expect(bar).toBeHidden();
      await expect(canvas).toHaveJSProperty('width', 200);
      await expect(canvas).toHaveJSProperty('height', 260);
      await expect(first).toBeFocused();
      summary = await phoneSummary(page);
      expect(summary.pending).toBe(false);
      await check('failed');

      await first.click();
      await expectPhoneWords(page, 'sending');
      await expect(drawer).toBeHidden();
      await phoneProgress(page, 0.7);
      await expect(bar).toHaveJSProperty('value', 0.7);
      summary = await phoneSummary(page);
      expect(summary.pending).toBe(true);
      expect(summary.sends).toHaveLength(3);
      expect(summary.sends[2]).toEqual({
        name: 'receipt-b.png', type: 'image/png', size: PHOTO_B.buffer.length, sameAsPrevious: true,
      });
      await phoneResolve(page);
      await expectPhoneWords(page, 'sent');
      await expect(first).toHaveText('Take another');
      await expect(first).toBeVisible();
      await expect(library).toBeVisible();
      await expect(page.locator('.stamp')).toBeVisible();
      await expect(page.locator('#when')).toHaveText(/\d{1,2}:\d{2}/);
      await expect(first).toBeFocused();
      summary = await phoneSummary(page);
      expect(summary.pending).toBe(false);
      expect(summary.helloCalls).toBe(1);
      expect(summary.sends).toHaveLength(3);
      await check('retry-sent');

      expect(problems, 'audit and layout').toEqual([]);
    });
  }
}
