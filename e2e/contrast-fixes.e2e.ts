// The five owner-approved contrast fixes, measured on rendered pixels.
import { expect, test, type Page } from '@playwright/test';
import { measureTextContrast } from './realContrast';

test.use({ viewport: { width: 1200, height: 780 }, deviceScaleFactor: 2 });

async function openScene(page: Page, scene: string, theme: 'light' | 'dark', size = 100) {
  await page.clock.setFixedTime(new Date('2026-12-20T10:00:00Z'));
  await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
  await page.goto(`/dev.html?scene=${scene}&theme=${theme}&size=${size}&predraw`);
  await page.waitForFunction(() => Boolean(window.ligpitDev));
  await page.waitForTimeout(700);
  await page.evaluate(() => Promise.all(document.getAnimations()
    .filter((animation) => animation.effect?.getTiming().iterations !== Infinity)
    .map((animation) => animation.finished.catch(() => {}))));
}

async function ratios(page: Page, match: (selector: string, text: string) => boolean) {
  const report = await measureTextContrast(page);
  return report.measurements
    .filter((item) => match(item.selector, item.text))
    .map((item) => ({ selector: item.selector, text: item.text, ratio: item.ratio }));
}

test('light desk Remove… is readable over the paper shadow', async ({ page }) => {
  await openScene(page, 'four', 'light');
  const got = await ratios(page, (selector, text) => selector.includes('remove-ask') || text.includes('Remove'));
  console.log('Q95 spot1', JSON.stringify(got));
  expect(got.length).toBeGreaterThan(0);
  for (const item of got) expect(item.ratio, `${item.selector} "${item.text}"`).toBeGreaterThanOrEqual(4.5);
});

test('light About addresses are readable beside the letter shadow', async ({ page }) => {
  for (const scene of ['about', 'update-about-on']) {
    await openScene(page, scene, 'light');
    const got = await ratios(page, (selector, text) => selector.includes('span.mono') && text.startsWith('https://'));
    console.log('Q95 spot2', scene, JSON.stringify(got));
    expect(got.length, scene).toBe(2);
    for (const item of got) expect(item.ratio, `${scene} ${item.selector}`).toBeGreaterThanOrEqual(4.5);
  }
});

test('dark About Support Ligpit stays readable above the letter shadow', async ({ page }) => {
  for (const scene of ['about', 'update-about-on']) {
    await openScene(page, scene, 'dark');
    const got = await ratios(page, (selector, text) => selector.includes('button.primary.large') && text.includes('Support Ligpit'));
    console.log('Q95 spot3', scene, JSON.stringify(got));
    expect(got.length, scene).toBe(1);
    expect(got[0]!.ratio, scene).toBeGreaterThanOrEqual(4.5);
  }
});

test('hovered Move to Trash stays readable in the remove dialog', async ({ page }) => {
  for (const theme of ['light', 'dark'] as const) {
    await openScene(page, 'four', theme);
    await page.locator('.stage [data-remove]').click();
    await page.locator('.remove-card').waitFor();
    await page.locator('.remove-do').hover();
    await page.waitForTimeout(100);
    const got = await ratios(page, (selector, text) => selector.includes('remove-do') && text.includes('Move to'));
    console.log('Q95 spot4', theme, JSON.stringify(got));
    expect(got.length, theme).toBe(1);
    expect(got[0]!.ratio, theme).toBeGreaterThanOrEqual(4.5);
  }
});

test('busy remove buttons stay readable while they wait', async ({ page }) => {
  for (const theme of ['light', 'dark'] as const) {
    await openScene(page, 'four', theme);
    await page.locator('.stage [data-remove]').click();
    await page.locator('.remove-card').waitFor();
    const styles = () => page.locator('.remove-acts button').evaluateAll((els) => els.map((el) => {
      const style = getComputedStyle(el);
      return { background: style.backgroundColor, color: style.color, opacity: style.opacity };
    }));
    const ready = await styles();
    await page.evaluate(() => { (window as unknown as { __q95Release?: () => void }).__q95Release = window.ligpitDev!.hold('remove_file'); });
    await page.locator('.remove-do').click();
    await page.locator('.remove-card[aria-busy="true"]').waitFor();
    const busy = await styles();
    expect(busy).toHaveLength(ready.length);
    for (let i = 0; i < busy.length; i += 1) {
      expect(busy[i]!.opacity, `${theme} button ${i} busy opacity`).toBe('1');
      expect(busy[i]!.background, `${theme} button ${i} busy surface`).not.toBe(ready[i]!.background);
    }
    const got = await ratios(page, (selector) => selector.includes('button.secondary'));
    console.log('Q95 spot5', theme, JSON.stringify(got));
    expect(got.length, theme).toBe(2);
    for (const item of got) expect(item.ratio, `${theme} ${item.selector}`).toBeGreaterThanOrEqual(4.5);
    await page.evaluate(() => { (window as unknown as { __q95Release?: () => void }).__q95Release?.(); });
  }
});
