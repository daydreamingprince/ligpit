// The words can be made larger, and every screen still holds them.
import { expect, test, type Page } from '@playwright/test';
import { layoutIssues } from './layout';
import { SCREENS, show } from './sizeScreens';
import { devCalls, modKey, openApp, SHELF_COUNTS } from './support';

/**
 * Controls that are cut by an edge they cannot be scrolled out from under, or that something
 * else lies on top of. Only the top layer is looked at: what is behind it is meant to be covered.
 */
const hidden = (page: Page) =>
  page.evaluate(() => {
    const top = document.querySelector('.drop') ? null
      : (document.querySelector('.pop') ?? document.querySelector('.news') ?? document.querySelector('.about') ?? document.querySelector('.keys-card')
        ?? document.querySelector('.size-card') ?? document.querySelector('.scrim') ?? document.querySelector('.preview') ?? document.querySelector('.win'));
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

for (const screen of SCREENS)
  for (const size of [100, 115, 130, 150, 175, 200])
    test(`${screen.name} holds at ${size}%, in the smallest window and the usual one`, async ({ page }) => {
      const issues: string[] = [];
      for (const [width, height] of [[960, 640], [1200, 780]] as const) {
        await page.setViewportSize({ width, height });
        await show(page, screen, size);
        for (const issue of [...(await layoutIssues(page)), ...(await hidden(page))]) issues.push(`${width}: ${issue}`);
      }
      expect(issues).toEqual([]);
    });

test('the keys change the size, a restart keeps it, and it is there before the first screen', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS, textSize: 150 });
  await expect(page.locator('html')).toHaveAttribute('style', /font-size: 150%/);
  const mod = await modKey(page);
  await page.keyboard.press(`${mod}+Equal`);
  await expect(page.locator('[data-text-size-said]')).toHaveText('Text size 175%');
  await page.keyboard.press(`${mod}+NumpadSubtract`);
  await page.keyboard.press(`${mod}+Digit0`);
  await expect(page.getByRole('button', { name: 'Text size, 100%' })).toBeVisible();
  await expect.poll(() => devCalls(page, 'set_text_size')).toContainEqual({ textSize: 100 });
});

test('the keys work while a word is being changed, and leave the word alone', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }] });
  const word = page.getByRole('textbox', { name: /hedge|item/i }).first();
  await word.click();
  const before = await word.textContent();
  await page.keyboard.press(`${await modKey(page)}+Equal`);
  await expect(page.getByRole('button', { name: 'Text size, 115%' })).toBeVisible();
  await expect(word).toBeFocused();
  await expect(word).toHaveText(before!);
});
