// The main screens in Windows high contrast, as Chromium imitates it.
import { expect, test, type Page } from '@playwright/test';
import { SCREENS, show } from './sizeScreens';

test.use({ viewport: { width: 1093, height: 580 }, deviceScaleFactor: 1.25, forcedColors: 'active' });
test.skip(({ browserName }) => browserName !== 'chromium', 'only Chromium imitates forced colours');

const open = (page: Page, name: string) => show(page, SCREENS.find((screen) => screen.name === name)!, 100);
const style = (page: Page, selector: string, property: string) =>
  page.locator(selector).first().evaluate((el, name) => getComputedStyle(el).getPropertyValue(name), property);
const hasEdge = async (page: Page, selector: string) => {
  expect(await style(page, selector, 'border-top-style'), selector).toBe('solid');
};
const filled = async (page: Page, selector: string, plain: string) => {
  expect(await style(page, selector, 'background-color'), selector).not.toBe(await style(page, plain, 'background-color'));
};

test('the desk keeps its edges, the chosen paper and the drawer it goes to', async ({ page }) => {
  await open(page, 'desk-4');
  await hasEdge(page, '.front');
  await hasEdge(page, '.chip.on');
  expect(await style(page, '.drawer.goes .front', 'border-top-width')).toBe('3px');
  await filled(page, '.pile-list li[aria-selected="true"]', '.pile-list li[aria-selected="false"]');
  await expect(page.locator('.grain').first()).toBeHidden();
  await page.keyboard.press('Tab');
  expect(await style(page, ':focus', 'outline-style')).toBe('solid');
});

test('popups, cards and an open drawer have edges and show what is chosen', async ({ page }) => {
  await open(page, 'menu');
  await hasEdge(page, '.pop');
  await filled(page, '.pop [aria-checked="true"]', '.pop [aria-checked="false"]');
  for (const [name, selector] of [['keys', '.keys-card'], ['size-card', '.size-card'], ['first-run', '.sheet-card'], ['filed', '.slip.on'], ['search-start', '.search']] as const) {
    await open(page, name);
    await hasEdge(page, selector);
  }
  await open(page, 'drawer');
  await hasEdge(page, '.shelfview .tray');
  await filled(page, '.shelf-row[aria-selected="true"]', '.shelf-row[aria-selected="false"]');
  await open(page, 'grid');
  await filled(page, '.grid li[aria-selected="true"]', '.grid li[aria-selected="false"]');
  await filled(page, '.seg [aria-pressed="true"]', '.seg [aria-pressed="false"]');
});

test('a searched word stays readable and a button that is off looks off', async ({ page }) => {
  await open(page, 'search');
  await filled(page, '.hit[aria-selected="true"]', '.hit[aria-selected="false"]');
  const mark = page.locator('.hit[aria-selected="false"] mark').first();
  expect(await mark.evaluate((el) => getComputedStyle(el).color)).toBe(await style(page, '.hit[aria-selected="false"]', 'color'));
  await open(page, 'desk-locked');
  const off = await style(page, '.say .primary', 'color');
  await open(page, 'desk-4');
  expect(off).not.toBe(await style(page, '.say .primary', 'color'));
});
