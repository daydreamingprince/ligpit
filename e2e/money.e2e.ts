import { expect, test } from '@playwright/test';
import { auditPage } from './audit';
import { layoutIssues } from './layout';

test('Money opens from the top bar, brings a paper out and goes back to the desk', async ({ page }) => {
  await page.goto('/dev.html?scene=money');
  const line = page.getByRole('button', { name: /^Kopi Alon, ₱?285\.00/ });
  await line.click();
  await expect(page.getByRole('button', { name: /^Look closer at Kopi Alon/ })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(line).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('group', { name: 'Drawers' })).toBeVisible();
  await expect(page.locator('.win')).toBeFocused();
});

test('the three places share one header, one way back and the same keys', async ({ page }) => {
  await page.goto('/dev.html?scene=money');
  await expect(page.locator('.rc')).toBeVisible();
  await page.keyboard.press('Escape');
  // Leaving hands the keyboard back to the desk; wait for that before using a button.
  await expect(page.getByRole('group', { name: 'Drawers' })).toBeVisible();
  await expect(page.locator('.win')).toBeFocused();
  for (const [name, key] of [['Coming Up', 'u'], ['Money', 'r'], ['QR codes', 'q']] as const) {
    const entry = page.getByRole('button', { name, exact: true });
    // By its button: the place is marked, and Escape comes back to the button.
    await entry.focus();
    await page.keyboard.press('Enter');
    await expect(entry).toHaveAttribute('aria-current', 'page');
    await expect(page.getByRole('heading', { level: 1, name })).toBeVisible();
    await expect(page.getByRole('button', { name: /Back to desk/ })).toBeVisible();
    await expect(page.getByRole('group', { name: 'Drawers' })).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(entry).toBeFocused();
    // Let the leave step finish before moving the keyboard, so the two cannot race.
    await page.evaluate(() => new Promise((resolve) => setTimeout(resolve, 0)));
    // By its key: Escape comes back to the desk. On the desk with waiting papers R is
    // the basket's key (main's newer look), so the hidden Money key is tried from QR codes.
    await page.locator('.win').focus();
    if (name === 'Money') await page.keyboard.press('q');
    await page.keyboard.press(key);
    await expect(entry).toHaveAttribute('aria-current', 'page');
    await expect(page.getByRole('heading', { level: 1, name })).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.getByRole('group', { name: 'Drawers' })).toBeVisible();
    await expect(page.locator('.win')).toBeFocused();
  }
});

test('Search opens over a place and Escape comes back to it', async ({ page }) => {
  await page.goto('/dev.html?scene=qr');
  await expect(page.locator('.qr-sheet')).toBeVisible();
  // The place's own field takes focus first; Search opens after it.
  await expect(page.locator('.qr-find')).toBeFocused();
  await page.keyboard.press('ControlOrMeta+k');
  await expect(page.getByRole('dialog', { name: 'Search' })).toBeVisible();
  await expect(page.getByRole('combobox', { name: 'Search names and words' })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog', { name: 'Search' })).toHaveCount(0);
  await expect(page.getByRole('heading', { level: 1, name: 'QR codes' })).toBeVisible();
});

for (const [width, zoom] of [[960, '100%'], [960, '200%'], [1200, '200%']] as const) {
  test(`the top bar fits at ${width} wide with ${zoom} text`, async ({ page }) => {
    await page.setViewportSize({ width, height: 640 });
    await page.goto('/dev.html?scene=money');
    await expect(page.locator('.rc')).toBeVisible();
    await page.evaluate((size) => (document.documentElement.style.fontSize = size), zoom);
    const out = await page.evaluate(() => [...document.querySelectorAll('.top button')].filter((el) => {
      const box = el.getBoundingClientRect();
      return box.right > window.innerWidth + 1 || box.left < -1 || el.scrollWidth > el.clientWidth + 1;
    }).map((el) => el.textContent));
    expect(out).toEqual([]);
  });
}

for (const theme of ['light', 'dark']) {
  test(`Money fits the smallest window, ${theme}`, async ({ page }) => {
    await page.setViewportSize({ width: 960, height: 640 });
    await page.goto(`/dev.html?scene=money&theme=${theme}`);
    await page.getByRole('button', { name: /^Total in Philippine Peso/ }).click();
    await expect(page.getByRole('region', { name: /papers behind this line/ })).toBeInViewport();
    const wide = await page.evaluate(() => [...document.querySelectorAll('.money, .money-scroll, .rc')].filter((el) => el.scrollWidth > el.clientWidth + 1).length);
    expect(wide).toBe(0);
  });
}

test('the Money page and the amount sentence have names and readable contrast', async ({ page }) => {
  for (const theme of ['light', 'dark']) {
    for (const scene of ['money', 'money-year', 'money-paper', 'amount-unknown', 'amount-doubt']) {
      await page.goto(`/dev.html?scene=${scene}&theme=${theme}`);
      await expect(page.locator(scene.startsWith('amount') ? '.sentence' : scene === 'money-year' ? '.year h2' : '.rc')).toBeVisible();
      if (scene === 'money-paper') await expect(page.locator('.behind-paper')).toBeVisible();
      expect(await auditPage(page), `${scene} ${theme}`).toEqual([]);
    }
  }
});

test('the amount sentence holds at 200% text in the smallest window', async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  for (const scene of ['amount-known', 'amount-unknown', 'amount-doubt']) {
    await page.goto(`/dev.html?scene=${scene}`);
    await expect(page.locator('.sentence')).toBeVisible();
    await page.evaluate(() => (document.documentElement.style.fontSize = '200%'));
    await expect(page.locator('.sentence')).toBeVisible();
    expect(await layoutIssues(page), scene).toEqual([]);
  }
});

test('the currency question works by keyboard alone', async ({ page }) => {
  await page.goto('/dev.html?scene=amount-unknown');
  const ask = page.getByRole('button', { name: 'Which currency? Choose' });
  await expect(ask).toBeVisible();
  await expect(page.locator('.sentence')).toContainText('for 1,240.00 which currency?.');
  expect(await ask.evaluate((el) => getComputedStyle(el).marginLeft)).toBe('0px');
  await expect(page.getByText('This paper doesn’t say which currency. Choose it, or file it without one.')).toBeVisible();
  await ask.focus();
  await page.keyboard.press('Enter');
  const menu = page.getByRole('dialog', { name: 'Currency and direction' });
  await expect(menu).toBeVisible();
  await expect(menu.locator('button[data-code="PHP"]')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('textbox', { name: /^Amount/ })).toHaveText('₱1,240.00');
  await expect(page.locator('.sentence')).toContainText('for ₱1,240.00.');
});

test('the year view never breaks an amount inside a number at any text size or window width', async ({ page }) => {
  test.setTimeout(240_000);
  const widths = [
    { width: 960, height: 640 },
    { width: 1200, height: 780 },
    { width: 1440, height: 900 },
  ];
  for (const viewport of widths) {
    await page.setViewportSize(viewport);
    for (const size of [100, 150, 200]) {
      for (const theme of ['light', 'dark']) {
        for (const scene of ['money-year', 'money-year-large']) {
          await page.goto(`/dev.html?scene=${scene}&theme=${theme}`);
          if (size !== 100) await page.evaluate((value) => (document.documentElement.style.fontSize = `${value}%`), size);
          await expect(page.locator('.year-strips')).toBeVisible();
          await page.evaluate(() => document.fonts.ready);
          await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
          const broken = await page.evaluate(() => {
            const found: string[] = [];
            for (const month of document.querySelectorAll<HTMLElement>('.year-strips li')) {
              const amount = month.querySelector<HTMLElement>('.year-amount');
              if (!amount) continue;
              const box = month.getBoundingClientRect();
              const label = (amount.textContent ?? '').trim();
              const walker = document.createTreeWalker(amount, NodeFilter.SHOW_TEXT);
              while (walker.nextNode()) {
                const node = walker.currentNode as Text;
                const text = node.textContent ?? '';
                for (const match of text.matchAll(/[0-9][0-9,.]*/g)) {
                  const start = match.index ?? 0;
                  const tops = new Set<number>();
                  for (let i = 0; i < match[0].length; i += 1) {
                    const range = document.createRange();
                    range.setStart(node, start + i);
                    range.setEnd(node, start + i + 1);
                    const rect = range.getBoundingClientRect();
                    if (rect.width < 1 || rect.height < 1) continue;
                    tops.add(Math.round(rect.top));
                    if (rect.left < box.left - 1 || rect.right > box.right + 1) {
                      found.push(`amount ${label} does not fit its month at ${Math.round(rect.left)}..${Math.round(rect.right)} outside ${Math.round(box.left)}..${Math.round(box.right)}`);
                    }
                  }
                  if (tops.size > 1) found.push(`amount ${label} breaks inside the number`);
                }
              }
            }
            return found;
          });
          const where = `${scene} ${theme} ${viewport.width}x${viewport.height} ${size}% text`;
          expect(broken, where).toEqual([]);
          expect(await layoutIssues(page), where).toEqual([]);
          if (scene === 'money-year-large') {
            await expect(page.locator('.year-amount').first()).toHaveText('1,234,567.89');
          }
        }
      }
    }
  }
});
