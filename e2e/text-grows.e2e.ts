// At the largest text size and at 200% every word is at least 1.8 times its usual size.
import { expect, test, type Page } from '@playwright/test';
import { layoutIssues } from './layout';
import { SCREENS, show } from './sizeScreens';

test.setTimeout(600_000);

const SCENES = [
  'amount-known', 'amount-unknown', 'amount-doubt',
  'filed-amount', 'filed-amount-add', 'filed-amount-ask',
  'moneypage', 'moneypage-new', 'moneypage-empty', 'moneypage-year', 'moneypage-paper', 'moneypage-settle',
  'due-desk', 'due-list', 'due-later', 'due-times', 'due-blocked', 'due-none', 'due-editor', 'due-editor-add',
  'qr', 'qr-empty', 'qr-sealed', 'qr-link', 'qr-dropped', 'desk-has-code',
  'update-ask', 'update-available', 'update-downloading', 'update-restart', 'update-offline', 'update-done',
  'update-about-off', 'update-about-on', 'about',
  'remove-only', 'remove-no-bin',
];

type Word = { sig: string; size: number; text: string };

async function measured(page: Page): Promise<Word[]> {
  return page.evaluate(() => {
    const out: { sig: string; size: number; text: string }[] = [];
    const seen = new Map<string, number>();
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode as Text;
      const text = (node.textContent ?? '').trim().replace(/\s+/g, ' ');
      const el = node.parentElement;
      if (!text || !el || el.closest('.sr, script, style')) continue;
      const style = getComputedStyle(el);
      const rect = el.getBoundingClientRect();
      if (style.display === 'none' || style.visibility === 'hidden' || Number(style.opacity) === 0) continue;
      if (rect.width < 1 || rect.height < 1 || parseFloat(style.fontSize) <= 0) continue;
      const cls = typeof el.className === 'string' ? el.className.trim().split(/\s+/).slice(0, 3).join('.') : '';
      const base = `${el.tagName.toLowerCase()}${el.id ? '#' + el.id : ''}${cls ? '.' + cls : ''}|${text.slice(0, 30)}`;
      const n = seen.get(base) ?? 0;
      seen.set(base, n + 1);
      out.push({ sig: `${base}#${n}`, size: parseFloat(style.fontSize), text });
    }
    return out;
  });
}

async function waitScene(page: Page, name: string) {
  await page.waitForFunction(() => Boolean(window.ligpitDev));
  if (name.startsWith('update-about')) await page.locator('.about').waitFor({ state: 'visible' });
  else if (name.startsWith('update-')) await page.locator('.upd, .about').first().waitFor({ state: 'visible' });
  else if (name === 'due-editor' || name === 'due-editor-add') await page.locator('.filed .reminder').waitFor({ state: 'visible' });
  else if (name.startsWith('filed-amount')) await page.locator('.filed').waitFor({ state: 'visible' });
  else if (name === 'moneypage-year') await page.locator('.mp-month').first().waitFor({ state: 'visible' });
  else if (name === 'moneypage-paper') await page.locator('.behind-paper').first().waitFor({ state: 'visible' });
  else if (name === 'moneypage-empty') await page.locator('.mp-jump').waitFor({ state: 'visible' });
  else if (name === 'moneypage-settle') await page.locator('.mp-settle').waitFor({ state: 'visible' });
  else if (name.startsWith('moneypage')) {
    await page.locator('.mp-rc').waitFor({ state: 'visible' });
    if (name !== 'moneypage-new') await page.locator('.mp-rc .mp-line').first().waitFor({ state: 'visible' });
  }
  else if (name === 'due-blocked') await page.locator('.times-blocked').waitFor({ state: 'visible' });
  else if (name === 'due-later') await page.locator('.due-more').waitFor({ state: 'visible' });
  else if (name === 'qr-dropped') await page.locator('.qr-drop').waitFor({ state: 'visible' });
  else if (name === 'about') await page.locator('.about').waitFor({ state: 'visible' });
  else if (name === 'remove-only' || name === 'remove-no-bin') await page.locator('.stage [data-remove]').waitFor({ state: 'visible' });
  else await page.waitForTimeout(550);
  await page.evaluate(() => Promise.all(document.getAnimations()
    .filter((a) => a.effect?.getTiming().iterations !== Infinity)
    .map((a) => a.finished.catch(() => {}))));
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
}

async function openScene(page: Page, name: string, size: number) {
  await page.goto(`/dev.html?scene=${name}&theme=light&size=${size}`);
  await waitScene(page, name);
  if (name === 'remove-only' || name === 'remove-no-bin') {
    const button = page.locator('.stage [data-remove]').first();
    await button.click();
    await page.locator('.remove-card').waitFor();
  }
}

const hidden = (page: Page) =>
  page.evaluate(() => {
    const top = document.querySelector('.drop') ? null
      : (document.querySelector('.qr-drop') ?? document.querySelector('.qr-pick') ?? document.querySelector('.qr-full')
        ?? document.querySelector('.remove-card') ?? document.querySelector('.pop') ?? document.querySelector('.news') ?? document.querySelector('.about')
        ?? document.querySelector('.keys-card') ?? document.querySelector('.size-card') ?? document.querySelector('.scrim') ?? document.querySelector('.preview') ?? document.querySelector('.win'));
    const found: string[] = [];
    for (const el of top?.querySelectorAll<HTMLElement>('button, a[href], input, [role="option"], [role="menuitemradio"], .ed') ?? []) {
      if (el.closest('.sr') || getComputedStyle(el).visibility === 'hidden') continue;
      const box = el.getClientRects()[0];
      if (!box || box.width < 1) continue;
      let { left, right, top: up, bottom } = box;
      let scrolls = false;
      for (let node = el.parentElement; node; node = node.parentElement) {
        const style = getComputedStyle(node);
        if (style.overflowY === 'visible' && style.overflowX === 'visible') continue;
        const edge = node.getBoundingClientRect();
        if (/auto|scroll/.test(style.overflowY) && node.scrollHeight > node.clientHeight + 1) scrolls = true;
        left = Math.max(left, edge.left);
        right = Math.min(right, edge.right);
        up = Math.max(up, edge.top);
        bottom = Math.min(bottom, edge.bottom);
      }
      right = Math.min(right, window.innerWidth);
      bottom = Math.min(bottom, window.innerHeight);
      const name = `${el.tagName.toLowerCase()}.${el.className} "${(el.textContent ?? '').trim().slice(0, 30)}"`;
      if (scrolls) continue;
      if (right - left < box.width - 2 || bottom - up < box.height - 2) {
        found.push(`cut off: ${name}`);
        continue;
      }
      const at = document.elementFromPoint((left + right) / 2, (up + bottom) / 2);
      if (at && !el.contains(at) && !at.contains(el) && !at.closest('.slip')) found.push(`covered: ${name} by ${at.tagName.toLowerCase()}.${at.className}`);
    }
    return found;
  });

function compare(screen: string, base: Word[], big: Word[]): string[] {
  const map = new Map(big.map((word) => [word.sig, word]));
  const bad: string[] = [];
  for (const word of base) {
    const next = map.get(word.sig);
    if (!next) continue;
    const ratio = next.size / word.size;
    if (ratio < 1.8) bad.push(`${screen}: "${word.text.slice(0, 30)}" ${word.size}->${next.size} (${ratio.toFixed(2)}x)`);
  }
  return bad;
}

test('every word grows at least 1.8 times at 200% text, with nothing cut or covered', async ({ page }) => {
  await page.setViewportSize({ width: 1200, height: 780 });
  const bad: string[] = [];
  const issues: string[] = [];
  for (const screen of SCREENS) {
    await show(page, screen, 100);
    const base = await measured(page);
    await show(page, screen, 200);
    bad.push(...compare(screen.name, base, await measured(page)));
    for (const issue of [...(await layoutIssues(page)), ...(await hidden(page))]) issues.push(`${screen.name}: ${issue}`);
  }
  for (const name of SCENES) {
    await openScene(page, name, 100);
    const base = await measured(page);
    await openScene(page, name, 200);
    bad.push(...compare(name, base, await measured(page)));
    for (const issue of [...(await layoutIssues(page)), ...(await hidden(page))]) issues.push(`${name}: ${issue}`);
  }
  expect(bad).toEqual([]);
  expect([...new Set(issues)]).toEqual([]);
});
