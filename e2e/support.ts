import { expect, type Locator, type Page } from '@playwright/test';
import type { FakeCore, Scenario } from '../src/dev/fakeCore';
import type { FakePaper, Sample } from '../src/dev/papers';

export interface InboxSetup {
  id: number;
  key: string;
  overrides?: Partial<Sample>;
  view?: Partial<FakePaper['view']>;
  suggestion?: Partial<FakePaper['suggestion']>;
}

export interface Setup {
  status?: Scenario['status'];
  windowVisible?: Scenario['windowVisible'];
  reminders?: Scenario['reminders'];
  inbox?: InboxSetup[];
  shelves?: Scenario['shelves'];
  mute?: boolean;
  textSize?: number;
  syncKind?: Scenario['syncKind'];
  /** Opens a hidden screen only for the browser visits of its code. */
  place?: 'codes';
  failures?: Scenario['failures'];
  dropped?: Scenario['dropped'];
  picked?: Scenario['picked'];
  pageCount?: number;
  folders?: Scenario['folders'];
  nameTaken?: boolean;
  recent?: Scenario['recent'];
  /** Puts the pretend codes in the QR view. */
  codes?: boolean;
  stores?: Scenario['stores'];
  documents?: Scenario['documents'];
  importDelayMs?: Scenario['importDelayMs'];
  pdfSaveDelayMs?: Scenario['pdfSaveDelayMs'];
  pdfSaveWarning?: Scenario['pdfSaveWarning'];
  onlyCopy?: Scenario['onlyCopy'];
  noTrash?: Scenario['noTrash'];
  /** What the pretend folder holds about money. */
  book?: Scenario['book'];
  cancelSave?: boolean;
  whatsNew?: 'real' | 'three' | 'long' | 'empty' | 'unreadable';
}

export interface DevCall {
  cmd: string;
  args: Record<string, unknown>;
}

export type DevCore = FakeCore;

declare global {
  interface Window {
    __LIGPIT_SETUP__?: Setup;
    __releases?: Record<string, () => void>;
    ligpitDev?: DevCore;
  }
}

export const SHELVES = ['Receipts', 'Warranties', 'Bills', 'IDs', 'Medical', 'Important'] as const;
export const SHELF_COUNTS: [number, string | null][] = [
  [31, '2026-12-09_Cobble-Cycles_bike-service-receipt.jpg'],
  [8, '2026-11-02_Juniper-Home_kettle-warranty.pdf'],
  [19, '2026-11-28_Northlight_power-bill.pdf'],
  [4, '2026-08-14_Port-Ellery_library-card.jpg'],
  [6, '2026-12-06_Juniper-Street_prescription.pdf'],
  [11, '2026-10-01_Larkspur-Walk_tenancy-letter.pdf'],
];

/** Say which computer the page sees, whatever the test runs on. Call it before openApp. */
export async function pretend(page: Page, computer: 'mac' | 'windows') {
  await page.addInitScript((mac) => {
    const agent = navigator.userAgent.replace(/\([^)]*\)/, mac ? '(Macintosh; Intel Mac OS X 10_15_7)' : '(Windows NT 10.0; Win64; x64)');
    Object.defineProperty(navigator, 'platform', { configurable: true, get: () => (mac ? 'MacIntel' : 'Win32') });
    Object.defineProperty(navigator, 'userAgent', { configurable: true, get: () => agent });
  }, computer === 'mac');
}

export async function openApp(page: Page, setup: Setup = {}) {
  await page.addInitScript((value) => {
    window.__LIGPIT_SETUP__ = value;
  }, setup);
  await page.goto('/e2e/app.html');
  await page.waitForFunction(() => Boolean(window.ligpitDev));
  await expect(page.locator('.win')).toBeVisible();
}

export async function devCalls(page: Page, cmd: string) {
  return page.evaluate((name) => window.ligpitDev!.calls.filter((call) => call.cmd === name).map((call) => call.args), cmd);
}

export async function devFiled(page: Page) {
  return page.evaluate(() => window.ligpitDev!.filed);
}

export async function devDrag(page: Page, type: 'enter' | 'leave' | 'drop', paths: string[] = []) {
  await page.evaluate(
    async ({ kind, list }) => {
      await window.ligpitDev!.drag(kind, list);
    },
    { kind: type, list: paths },
  );
}

export async function devHold(page: Page, cmd: string) {
  await page.evaluate((name) => {
    window.__releases ??= {};
    window.__releases[name] = window.ligpitDev!.hold(name);
  }, cmd);
}

export async function devRelease(page: Page, cmd: string) {
  await page.evaluate((name) => {
    const release = window.__releases?.[name];
    delete window.__releases?.[name];
    release?.();
  }, cmd);
}

export async function devFail(page: Page, cmd: string, code: string | null) {
  await page.evaluate(({ name, value }) => window.ligpitDev!.fail(name, value), { name: cmd, value: code });
}

export async function devSetWindowVisible(page: Page, visible: boolean) {
  await page.evaluate((shown) => window.ligpitDev!.setWindowVisible(shown), visible);
}

export async function devSetStatus(page: Page, status: Record<string, unknown>) {
  await page.evaluate((value) => window.ligpitDev!.setStatus(value), status);
}

export async function devProgress(page: Page, progress: Record<string, unknown>) {
  await page.evaluate(async (value) => {
    await window.ligpitDev!.progress(value);
  }, progress);
}

export async function devFinishReading(page: Page, id: number) {
  await page.evaluate(async (paperId) => {
    await window.ligpitDev!.finishReading(paperId);
  }, id);
}

export async function isMac(page: Page) {
  return page.evaluate(() => /Mac|iPhone|iPad/.test(navigator.platform) || navigator.userAgent.includes('Mac OS'));
}

export async function modKey(page: Page) {
  return (await isMac(page)) ? 'Meta' : 'Control';
}

export async function focusWindow(page: Page) {
  await page.evaluate(() => {
    window.dispatchEvent(new Event('focus'));
  });
}

export async function selectedTextbox(page: Page, name: string | RegExp) {
  return page.getByRole('textbox', { name });
}

export async function replaceText(page: Page, locator: Locator, text: string, key: 'Enter' | 'Escape' = 'Enter') {
  await locator.click();
  await page.keyboard.press('ControlOrMeta+A');
  if (text) await page.keyboard.type(text);
  else await page.keyboard.press('Backspace');
  await page.keyboard.press(key);
}

export async function pressKey(page: Page, key: string) {
  await page.keyboard.press(key);
}

export async function waitForFocus(page: Page, selector: string) {
  await expect(page.locator(selector)).toBeFocused();
}
