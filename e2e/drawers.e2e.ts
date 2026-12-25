import { expect, test } from '@playwright/test';
import {
  devFiled, devHold, devRelease, focusWindow, openApp, pressKey, SHELF_COUNTS, SHELVES,
} from './support';

test('keys 1 to 6 choose each drawer and clicking a drawer only opens it', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [
      { id: 1, key: 'warranty' },
      { id: 2, key: 'receipt' },
    ],
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.locator('.win')).toBeFocused();

  for (let i = 0; i < SHELVES.length; i += 1) {
    const shelf = SHELVES[i]!;
    await pressKey(page, String(i + 1));
    await expect(page.locator('.say .chip')).toHaveAttribute('aria-label', `Drawer: ${shelf}. Change`);
    await expect(page.locator('.say .chip')).toHaveText(shelf);
    await expect(page.locator(`[data-shelf="${shelf}"]`)).toHaveAttribute(
      'aria-label',
      new RegExp(`^Open ${shelf}, \\d+ papers(\\. Last filed: .*)?\\. This paper goes here$`),
    );
    await expect(page.locator('.cabinet .drawer.goes')).toHaveCount(1);
    await expect(page.locator('[aria-live]')).toContainText(`Drawer: ${shelf}`);
    await expect(page.locator('.shelfview')).toHaveCount(0);
  }

  await pressKey(page, '3');
  await expect(page.locator('.say .chip')).toHaveText('Bills');
  await pressKey(page, 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Filed in Bills.');
  await expect(page.locator('.sentence')).toContainText('This is a receipt for the groceries from Fennel & Rye');
  await expect(page.locator('.say .chip')).toHaveText('Receipts');

  const bills = page.locator('[data-shelf="Bills"]');
  await expect(bills).toHaveAttribute('aria-label', /^Open Bills, 20 papers/);
  await bills.click();
  await expect(page.getByRole('heading', { name: 'Bills', exact: true })).toBeVisible();
  await expect(page.getByText('20 papers')).toBeVisible();
  // Opening Bills did not choose it for the waiting receipt.
  await expect(page.locator('.shelfview')).toBeVisible();
  await expect(page.locator('.say .chip')).toHaveCount(0);
  await page.getByRole('button', { name: /Back to desk/ }).click();
  await expect(page.locator('.say .chip')).toHaveText('Receipts');
  await expect(page.locator('.sentence')).toContainText('Fennel & Rye');
  await expect(page.locator('.win')).toBeFocused();
});

test('a drawer opens by keyboard, moves through its papers and opens an empty drawer', async ({ page }) => {
  await openApp(page, {
    shelves: [[0, null], [1, '2026-11-02_Juniper-Home_kettle-warranty.pdf'], [0, null], [0, null], [0, null], [0, null]],
    inbox: [{ id: 1, key: 'warranty' }],
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await pressKey(page, 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Filed in Warranties.');
  await expect(page.locator('.win')).toBeFocused();

  await page.locator('[data-shelf="Warranties"]').focus();
  await expect(page.locator('[data-shelf="Warranties"]')).toBeFocused();
  await pressKey(page, 'Enter');

  await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
  await expect(page.getByText('2 papers')).toBeVisible();
  const rows = page.getByRole('listbox', { name: 'Papers in Warranties' }).getByRole('option');
  await expect(rows).toHaveCount(2);
  await expect(rows.first()).toBeFocused();
  const firstName = await rows.first().textContent();
  await pressKey(page, 'ArrowDown');
  await expect(rows.nth(1)).toBeFocused();
  await expect(rows.nth(1)).toHaveAttribute('aria-selected', 'true');
  expect(await rows.nth(1).textContent()).not.toBe(firstName);

  await pressKey(page, 'Enter');
  await expect(page.getByRole('dialog')).toBeVisible();
  // One page, so there are no pages to move through.
  await expect(page.getByRole('button', { name: 'Zoom in' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Previous page' })).toHaveCount(0);
  await pressKey(page, 'Escape');
  await expect(page.getByRole('dialog')).toBeHidden();
  await expect(rows.nth(1)).toBeFocused();

  await pressKey(page, 'Escape');
  await expect(page.getByRole('heading', { name: 'Your desk is clear.' })).toBeVisible();
  const drawerButton = page.locator('[data-shelf="Warranties"]');
  await expect(drawerButton).toBeFocused();

  await page.locator('[data-shelf="Medical"]').click();
  await expect(page.getByText('Nothing in Medical yet.')).toBeVisible();
  await expect(page.getByText('Papers you file in this drawer show here.')).toBeVisible();
  // The drawer itself holds the keyboard, so the numbers and Escape work at once.
  await expect(page.getByRole('region', { name: / drawer$/ })).toBeFocused();
  await pressKey(page, 'Escape');
  await expect(page.getByRole('heading', { name: 'Your desk is clear.' })).toBeVisible();
  await expect(drawerButton).toBeFocused();
});

test('after a drawer is closed by keyboard, arrows return to the papers and Enter files', async ({ page }) => {
  await openApp(page, {
    shelves: [[0, null], [0, null], [0, null], [0, null], [0, null], [0, null]],
    inbox: [
      { id: 1, key: 'warranty' },
      { id: 2, key: 'receipt' },
    ],
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  const drawerButton = page.locator('[data-shelf="Warranties"]');
  await drawerButton.focus();
  await pressKey(page, 'Enter');
  await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(drawerButton).toBeFocused();
  await pressKey(page, 'ArrowDown');
  await expect(page.getByRole('option', { selected: true })).toHaveAccessibleName(/Groceries receipt/);
  await pressKey(page, 'Enter');
  await expect(page.locator('.slip.on')).toContainText('Filed in Receipts.');
  await expect(page.locator('.shelfview')).toHaveCount(0);
  expect(await devFiled(page)).toEqual([{ id: 2, edits: { shelf: 'Receipts' } }]);
});

test('no drawer opens by itself during quick filing, focus changes, resizing and slow answers', async ({ page }) => {
  const inbox = Array.from({ length: 8 }, (_, i) => ({
    id: i + 1,
    key: ['warranty', 'receipt', 'bill', 'medical', 'letter', 'warranty', 'receipt', 'bill'][i]!,
    overrides: {
      item: `paper ${i + 1}`,
      store: `Shop ${i + 1}`,
      date: '2026-03-04',
      shelf: SHELVES[i % SHELVES.length],
    },
  }));
  await openApp(page, { shelves: [[0, null], [0, null], [0, null], [0, null], [0, null], [0, null]], inbox });
  await expect(page.locator('.sentence')).toContainText('paper 1');
  await expect(page.locator('.win')).toBeFocused();

  const noDrawerOpen = async () => {
    await expect(page.locator('.shelfview')).toHaveCount(0);
    await expect(page.locator('[data-shelf][aria-label$="Open now"]')).toHaveCount(0);
  };

  await devHold(page, 'file_file');
  for (let i = 0; i < 6; i += 1) await pressKey(page, 'Enter');
  await expect(page.locator('.pile-list')).toHaveCount(1);
  await page.locator('.pile-list li').first().focus();
  await page.locator('.ed').first().focus();
  await expect(page.locator('.ed').first()).toBeFocused();
  await focusWindow(page);
  await page.getByRole('textbox', { name: /Item/ }).blur();
  await page.locator('.win').focus();
  await expect(page.locator('.win')).toBeFocused();
  for (const size of [
    { width: 960, height: 640 },
    { width: 1400, height: 820 },
    { width: 1080, height: 700 },
    { width: 960, height: 640 },
  ]) {
    await page.setViewportSize(size);
    await noDrawerOpen();
    await page.locator('[data-shelf="Warranties"]').hover();
    await noDrawerOpen();
  }
  await devRelease(page, 'file_file');
  await expect.poll(async () => (await devFiled(page)).length).toBe(6);
  await page.setViewportSize({ width: 1200, height: 780 });
  await expect(page.locator('.slip.on')).toContainText('Filed in');
  await expect.poll(() => page.locator('.ghost').count()).toBe(0);
  await noDrawerOpen();

  for (let i = 0; i < 2; i += 1) {
    await page.setViewportSize(i === 0 ? { width: 980, height: 660 } : { width: 1200, height: 780 });
    await pressKey(page, 'Enter');
    await noDrawerOpen();
    await focusWindow(page);
  }
  await expect(page.getByRole('heading', { name: 'Your desk is clear.' })).toBeVisible();
  await expect(page.getByText('8 papers are exactly where you’d look for them.')).toBeVisible();
  await noDrawerOpen();
  await expect(page.locator('.win')).toBeFocused();

  await page.locator('[data-shelf="Important"]').click();
  await expect(page.getByRole('heading', { name: 'Important', exact: true })).toBeVisible();
  await expect(page.getByText('1 paper')).toBeVisible();
});

test('a full drawer is grouped by year, and Page Down, End and Home move far', async ({ page }) => {
  await openApp(page, { shelves: [[400, null], [0, null], [0, null], [0, null], [0, null], [0, null]] });
  await page.locator('[data-shelf="Receipts"]').click();
  const list = page.getByRole('listbox', { name: 'Papers in Receipts' });
  await expect(list.getByRole('option')).toHaveCount(400);
  await expect(list.getByRole('group', { name: '2026' })).toBeVisible();
  const at = page.locator('.shelf-at');
  await expect(at).toContainText('1 of 400');
  await pressKey(page, 'PageDown');
  await expect(at).toContainText('11 of 400');
  await pressKey(page, 'End');
  await expect(at).toContainText('400 of 400');
  await expect(list.getByRole('option').last()).toBeFocused();
  await expect(list.getByRole('option').last()).toBeInViewport();
  await pressKey(page, 'Home');
  await expect(at).toContainText('1 of 400');
  await expect(list.getByRole('option').first()).toBeInViewport();
});

test('at twice the text size an open drawer still shows rows and the whole sentence', async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await openApp(page, { shelves: SHELF_COUNTS });
  await page.addStyleTag({ content: 'html { font-size: 200% }' });
  await page.locator('[data-shelf="Warranties"]').click();
  await expect(page.getByRole('option').first().locator('small')).toBeInViewport({ ratio: 1 });
  await expect(page.locator('.filed .chip')).toBeInViewport({ ratio: 1 });
  await expect(page.locator('.shelf-paper')).toBeHidden();
  await expect(page.getByRole('button', { name: 'Look closer', exact: true })).toBeVisible();
});

test('the open drawer says Open now inside its front at every window and text size', async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 600 });
  await openApp(page, { shelves: SHELF_COUNTS });
  await page.locator('[data-shelf="Warranties"]').click();
  await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
  for (const [width, height] of [[800, 600], [1024, 700], [1200, 780]] as const) {
    await page.setViewportSize({ width, height });
    for (const theme of ['light', 'dark']) {
      await page.evaluate((value) => { document.documentElement.dataset.theme = value; }, theme);
      for (const size of [100, 115, 130, 150, 175, 200]) {
        await page.evaluate((value) => { document.documentElement.style.fontSize = value === 100 ? '' : `${value}%`; }, size);
        await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
        const issues = await page.locator('[data-shelf="Warranties"]').evaluate((drawer) => {
          const found: string[] = [];
          const front = drawer.querySelector<HTMLElement>('.front')!;
          const verb = drawer.querySelector<HTMLElement>('.verb')!;
          const handle = drawer.querySelector<HTMLElement>('.pull b')!;
          const number = drawer.querySelector<HTMLElement>('.pull kbd')!;
          const style = getComputedStyle(verb);
          const box = front.getBoundingClientRect();
          const padLeft = Number.parseFloat(getComputedStyle(front).paddingLeft);
          const padRight = Number.parseFloat(getComputedStyle(front).paddingRight);
          const rect = (el: HTMLElement) => el.getBoundingClientRect();
          const vr = rect(verb);
          const hr = rect(handle);
          const nr = rect(number);
          if (!drawer.getAttribute('aria-label')?.endsWith('. Open now')) found.push('not marked Open now');
          if (verb.textContent !== 'Open now') found.push(`verb says ${verb.textContent}`);
          if (style.display === 'none' || style.visibility === 'hidden' || Number(style.opacity) === 0) {
            found.push('Open now is not shown');
            return found;
          }
          if (front.scrollWidth > front.clientWidth + 1) found.push(`front overflows (${front.scrollWidth} > ${front.clientWidth})`);
          if (verb.scrollWidth > verb.clientWidth + 1) found.push(`Open now clipped (${verb.scrollWidth} > ${verb.clientWidth})`);
          for (const [name, r] of [['Open now', vr], ['number', nr], ['handle', hr]] as const) {
            if (r.width < 1 || r.left < box.left + padLeft - 0.5 || r.right > box.right - padRight + 0.5) {
              found.push(`${name} outside front [${r.left.toFixed(1)}, ${r.right.toFixed(1)}] in [${(box.left + padLeft).toFixed(1)}, ${(box.right - padRight).toFixed(1)}]`);
            }
          }
          if (hr.width < 8) found.push(`handle too narrow (${hr.width.toFixed(1)})`);
          if (nr.right > hr.left + 0.5) found.push('number covers handle');
          if (hr.right > vr.left + 0.5) found.push('handle covers Open now');
          return found;
        });
        expect(issues, `${width}x${height} ${theme} ${size}%`).toEqual([]);
      }
    }
  }
});
