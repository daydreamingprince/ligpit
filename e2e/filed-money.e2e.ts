import { expect, test } from '@playwright/test';
import { auditPage } from './audit';
import { layoutIssues } from './layout';
import { devCalls, modKey, openApp, pretend } from './support';

const MONEY = { totalMinor: '125000', currency: 'PHP', moneyDirection: 'out' as const, amountNeedsCheck: false, currencyIsGuess: false };

const scenes = [
  ['filed-amount', 'for ₱1,240.00.'],
  ['filed-amount-add', 'Add the amount'],
  ['filed-amount-ask', 'which currency?'],
] as const;

for (const theme of ['light', 'dark']) {
  test(`filed amount scenes are readable, named and whole in ${theme}`, async ({ page }) => {
    for (const [scene, words] of scenes) {
      await page.goto(`/dev.html?scene=${scene}&theme=${theme}`);
      if (scene === 'filed-amount-add') await expect(page.getByRole('button', { name: 'Add the amount' })).toBeVisible();
      else await expect(page.locator('.filed .sentence')).toContainText(words);
      if (scene === 'filed-amount-ask') {
        await expect(page.locator('.filed .sentence')).toContainText('for 1,240.00 which currency?.');
        await expect(page.getByText('This paper doesn’t say which currency. Choose one if you know it.')).toBeVisible();
        await expect(page.getByText('Choose it, or file it without one.')).toHaveCount(0);
        expect(await page.locator('.cur-ask').evaluate((el) => getComputedStyle(el).marginLeft)).toBe('0px');
      }
      expect(await auditPage(page), `${scene} ${theme}`).toEqual([]);
      expect(await layoutIssues(page), `${scene} ${theme}`).toEqual([]);
    }
  });
}

for (const theme of ['light', 'dark']) {
  test(`the filed amount changes and comes back by keyboard alone in ${theme}`, async ({ page }) => {
    const mod = await modKey(page);
    await page.goto(`/dev.html?scene=filed-amount&theme=${theme}`);
    const sentence = page.locator('.filed .sentence');
    await expect(sentence).toContainText('for ₱1,240.00.');
    const change = page.getByRole('button', { name: 'PHP, money out. Change' });
    await change.focus();
    await page.keyboard.press('Enter');
    const menu = page.getByRole('dialog', { name: 'Currency and direction' });
    await expect(menu).toBeVisible();
    await expect(menu.locator('button').first()).toBeFocused();
    for (let i = 0; i < 3; i += 1) await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    await expect(sentence).toContainText('for ¥1,240.');
    await expect(page.getByRole('button', { name: 'JPY, money out. Change' })).toBeFocused();
    expect(await devCalls(page, 'money_set')).toContainEqual({ id: 1, currency: 'JPY' });
    await page.keyboard.press(`${mod}+z`);
    await expect(sentence).toContainText('for ₱1,240.00.');
    await expect(page.getByRole('button', { name: 'PHP, money out. Change' })).toBeFocused();
    expect(await devCalls(page, 'money_undo')).toEqual([{ id: 1 }]);

    const amount = page.getByRole('textbox', { name: /^Amount/ });
    await amount.focus();
    await page.keyboard.press('ControlOrMeta+A');
    await page.keyboard.type('1,300.50');
    await page.keyboard.press('Enter');
    await expect(sentence).toContainText('for ₱1,300.50.');
    expect(await devCalls(page, 'money_set')).toContainEqual({ id: 1, totalMinor: '130050' });
    await page.keyboard.press(`${mod}+z`);
    await expect(sentence).toContainText('for ₱1,240.00.');

    await change.focus();
    await page.keyboard.press('Enter');
    await page.getByRole('button', { name: 'Money in' }).focus();
    await page.keyboard.press('Enter');
    await expect(sentence).toContainText('It is money in: ₱1,240.00.');
    await expect(page.getByRole('button', { name: 'PHP, money in. Change' })).toBeFocused();
    expect(await devCalls(page, 'money_set')).toContainEqual({ id: 1, moneyDirection: 'in' });
    await page.keyboard.press(`${mod}+z`);
    await expect(sentence).toContainText('for ₱1,240.00.');
    await expect(page.getByRole('button', { name: 'PHP, money out. Change' })).toBeFocused();
  });
}

for (const theme of ['light', 'dark']) {
  test(`Add the amount and the currency question work by keyboard alone in ${theme}`, async ({ page }) => {
    const mod = await modKey(page);
    await page.goto(`/dev.html?scene=filed-amount-add&theme=${theme}`);
    const sentence = page.locator('.filed .sentence');
    await expect(sentence).not.toContainText('for ');
    const add = page.getByRole('button', { name: 'Add the amount' });
    await add.focus();
    await page.keyboard.press('Enter');
    const amount = page.getByRole('textbox', { name: /^Amount/ });
    await expect(amount).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(add).toBeFocused();
    await expect(page.getByRole('textbox', { name: /^Amount/ })).toHaveCount(0);
    await page.keyboard.press('Enter');
    await expect(amount).toBeFocused();
    await page.keyboard.type('12.50');
    await page.keyboard.press('Enter');
    await expect(sentence).toContainText('for 12.50 which currency?.');
    expect(await devCalls(page, 'money_set')).toContainEqual({ id: 1, totalMinor: '1250' });
    await page.getByRole('button', { name: 'Which currency? Choose' }).focus();
    await page.keyboard.press('Enter');
    const dialog = page.getByRole('dialog', { name: 'Currency and direction' });
    await expect(dialog).toBeVisible();
    await expect(dialog.locator('button[data-code="PHP"]')).toBeFocused();
    await page.keyboard.press('Enter');
    await expect(sentence).toContainText('for ₱12.50.');
    await expect(page.getByRole('button', { name: 'PHP, money out. Change' })).toBeFocused();
    expect(await devCalls(page, 'money_set')).toContainEqual({ id: 1, currency: 'PHP' });
    await page.keyboard.press(`${mod}+z`);
    await expect(sentence).toContainText('for 12.50 which currency?.');
    await expect(page.getByRole('button', { name: 'Which currency? Choose' })).toBeFocused();
  });
}

for (const theme of ['light', 'dark']) {
  test(`the check note is shown named and readable in ${theme}`, async ({ page }) => {
    await openApp(page, {
      shelves: [[0, null], [0, null], [0, null], [0, null], [0, null], [0, null]],
      inbox: [{
        id: 1,
        key: 'receipt',
        suggestion: { money: { ...MONEY, amountNeedsCheck: true } },
      }],
    });
    await page.evaluate((value) => { document.documentElement.dataset.theme = value; }, theme);
    await page.getByRole('button', { name: /File it/ }).click();
    await page.locator('[data-shelf="Receipts"]').click();
    const sentence = page.locator('.filed .filed-scroll > div:first-child > .sentence');
    await expect(sentence).toContainText('for ₱1,250.00.');
    await expect(page.getByRole('textbox', { name: 'Amount, please check' })).toHaveClass(/doubt/);
    await expect(page.getByText('Check the underlined amount. It was hard to read.')).toBeVisible();
    expect(await auditPage(page), `check note ${theme}`).toEqual([]);
  });
}

test('the remembered Money in line with a long name holds at 200% text in the smallest window', async ({ page }) => {
  const name = 'Northlight Shipyard and Marine Supply Company of the Southern Harbour';
  await page.setViewportSize({ width: 960, height: 640 });
  await openApp(page, {
    shelves: [[0, null], [0, null], [0, null], [0, null], [0, null], [0, null]],
    inbox: [{ id: 1, key: 'receipt', overrides: { store: name }, suggestion: { money: MONEY } }],
  });
  await page.getByRole('button', { name: /File it/ }).click();
  await page.locator('[data-shelf="Receipts"]').click();
  await expect(page.locator('.filed .sentence')).toContainText('for ₱1,250.00.');
  await page.evaluate(() => { document.documentElement.style.fontSize = '200%'; });
  await page.getByRole('button', { name: 'PHP, money out. Change' }).click();
  await page.getByRole('button', { name: 'Money in' }).click();
  const line = page.locator('.money-said');
  await expect(line).toContainText(`Money in saved. New papers from ${name} will start this way.`);
  await expect(line.getByRole('button', { name: /Undo/ })).toBeVisible();
  await line.scrollIntoViewIfNeeded();
  const wraps = await line.locator('.money-said-text').evaluate((el) => {
    const style = getComputedStyle(el);
    return el.getBoundingClientRect().height > Number.parseFloat(style.lineHeight) * 1.5;
  });
  expect(wraps).toBe(true);
  expect(await layoutIssues(page)).toEqual([]);
});

for (const [width, height] of [[1200, 780], [960, 640]] as const) {
  for (const zoom of [100, 200]) {
    for (const computer of ['mac', 'windows'] as const) {
      test(`a filed amount and a reminder with a note fit at ${width} wide with ${zoom}% text on ${computer}`, async ({ page }) => {
        await pretend(page, computer);
        await page.setViewportSize({ width, height });
        await openApp(page, {
          shelves: [[0, null], [0, null], [0, null], [0, null], [0, null], [0, null]],
          inbox: [{
            id: 1,
            key: 'warranty',
            view: { reminderNote: 'Pay at the counter on Quay Lane' },
            suggestion: { money: MONEY },
          }],
        });
        await page.getByRole('button', { name: /File it/ }).click();
        await page.locator('[data-shelf="Warranties"]').click();
        await expect(page.locator('.filed .filed-scroll > div:first-child > .sentence')).toContainText('for ₱1,250.00.');
        await page.evaluate((size) => { document.documentElement.style.fontSize = `${size}%`; }, zoom);
        await expect(page.locator('.filed .filed-scroll > div:first-child > .sentence')).toContainText('for ₱1,250.00.');
        const scroll = page.locator('.filed-scroll');
        await page.waitForTimeout(100);
        const metrics = await scroll.evaluate((el) => {
          const style = getComputedStyle(el);
          const r = el.getBoundingClientRect();
          return {
            overflow: el.scrollHeight > el.clientHeight + 1,
            mask: style.maskImage !== 'none' || style.webkitMaskImage !== 'none',
            top: r.top,
            bottom: r.bottom,
          };
        });
        if (metrics.overflow) expect(metrics.mask, 'the foot fades while there is more below').toBe(true);
        const remove = page.getByRole('button', { name: /^Remove / }).filter({ hasText: 'Remove…' }).last();
        await remove.scrollIntoViewIfNeeded();
        await expect(remove).toBeInViewport({ ratio: 1 });
        const visible = await scroll.evaluate((el) => {
          const box = el.getBoundingClientRect();
          const button = [...document.querySelectorAll<HTMLElement>('.filed-scroll > .remove-ask, .filed-scroll button')]
            .find((b) => (b.getAttribute('aria-label') ?? b.textContent ?? '').startsWith('Remove') && /Remove…/.test(b.textContent ?? ''));
          if (!button) return null;
          const r = button.getBoundingClientRect();
          const at = document.elementFromPoint((r.left + r.right) / 2, (r.top + r.bottom) / 2);
          return { inside: r.top >= box.top - 1 && r.bottom <= box.bottom + 1, hit: !!at && (button.contains(at) || button === at) };
        });
        expect(visible, 'Remove… is whole and not covered').toEqual({ inside: true, hit: true });
        expect(await layoutIssues(page)).toEqual([]);
      });
    }
  }
}

for (const [width, height] of [[1200, 780], [1024, 700], [960, 640]] as const) {
  for (const zoom of [100, 200]) {
    test(`the longest reminder time fits its box at ${width} wide with ${zoom}% text`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await page.goto('/dev.html?scene=due-times');
      await expect(page.getByRole('heading', { name: 'When to tell you' })).toBeVisible();
      await page.evaluate((size) => { document.documentElement.style.fontSize = `${size}%`; }, zoom);
      await page.evaluate(() => document.fonts.ready);
      const fits = await page.locator('#lead-bills').evaluate((el) => {
        const select = el as HTMLSelectElement;
        const style = getComputedStyle(select);
        const canvas = document.createElement('canvas').getContext('2d')!;
        canvas.font = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
        const text = canvas.measureText(select.selectedOptions[0]!.textContent!).width;
        // A native select keeps its dropdown arrow inside the box. Chromium
        // does not count that arrow in the CSS padding, so the visible text
        // area is smaller than width minus padding; leave 20px for the arrow
        // and 4px of air beside it.
        const border = Number.parseFloat(style.borderLeftWidth) + Number.parseFloat(style.borderRightWidth);
        const arrow = 20;
        const room = select.getBoundingClientRect().width
          - border
          - Number.parseFloat(style.paddingLeft)
          - Number.parseFloat(style.paddingRight)
          - arrow;
        return { text, room };
      });
      expect(fits.room, 'the words must fit beside the dropdown arrow').toBeGreaterThanOrEqual(fits.text + 4);
    });
  }
}

test('the due calendar keeps its leaf beside an open drawer without covering it', async ({ page }) => {
  for (const [width, height] of [[1200, 780], [960, 640]] as const) {
    await page.setViewportSize({ width, height });
    await page.goto('/dev.html?scene=due-desk');
    await page.locator('[data-shelf="Warranties"]').click();
    await expect(page.locator('.shelfview')).toBeVisible();
    const geometry = await page.evaluate(() => {
      const leaf = document.querySelector<HTMLElement>('.deskcal .leaf')!;
      const deskcal = document.querySelector<HTMLElement>('.deskcal')!;
      const drawer = document.querySelector<HTMLElement>('.shelfview')!;
      const l = leaf.getBoundingClientRect();
      const d = deskcal.getBoundingClientRect();
      const s = drawer.getBoundingClientRect();
      return {
        shown: getComputedStyle(leaf).display !== 'none' && l.width > 0 && l.height > 0,
        leafTop: l.top,
        leafRight: l.right,
        drawerBottom: s.bottom,
        drawerLeft: s.left,
        drawerRight: s.right,
        deskcalTop: d.top,
      };
    });
    expect(geometry.shown).toBe(true);
    expect(geometry.leafTop).toBeGreaterThanOrEqual(geometry.drawerBottom - 1);
    expect(geometry.deskcalTop).toBeGreaterThanOrEqual(geometry.drawerBottom - 1);
  }
});
