import { expect, test } from '@playwright/test';
import {
  devCalls, modKey, openApp, pressKey, SHELF_COUNTS, type InboxSetup,
} from './support';

test('search handles no result, accents, Filipino words, marks and keyboard opening', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [
      { id: 1, key: 'receipt', overrides: { store: 'Café Mabuhay', item: 'resibo ng kuryente', date: '2026-12-18', shelf: 'Receipts', ext: 'jpg' } },
      { id: 2, key: 'warranty', overrides: { store: 'Sari-Sari ng Mabuhay', item: 'isang taon', date: '2026-03-04', shelf: 'Warranties' } },
    ],
  });
  await expect(page.locator('.sentence')).toContainText('resibo ng kuryente');
  await expect(page.locator('.win')).toBeFocused();
  const mod = await modKey(page);

  await pressKey(page, `${mod}+k`);
  const dialog = page.getByRole('dialog', { name: 'Search' });
  await expect(dialog).toBeVisible();
  const field = dialog.getByRole('combobox', { name: 'Search names and words' });
  await expect(field).toBeFocused();
  await expect(dialog.getByText('Type a name, a shop or any word on the page.')).toBeVisible();

  await field.fill('zzzz');
  await expect(dialog.getByText('No papers match “zzzz”. Try fewer words, or part of a name.')).toBeVisible();
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option')).toHaveCount(0);

  await field.fill('cafe');
  const result = dialog.getByRole('listbox', { name: 'Results' }).getByRole('option');
  await expect(result).toHaveCount(1);
  // A waiting paper has the name it has on the desk; its file name shows when that is what matched.
  await expect(result.locator('.hit-title')).toHaveText('Resibo ng kuryente receipt, Café Mabuhay');
  await expect(result).toContainText('Café Mabuhay');
  await expect(result.locator('mark').first()).toHaveText('Café');
  await expect(dialog.getByText('1 paper. Arrows to move, Enter to look.')).toBeVisible();
  await expect(dialog.getByRole('group', { name: 'Words inside' })).toBeVisible();

  await field.fill('café');
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option')).toHaveCount(1);
  await field.fill('kuryente');
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option')).toHaveCount(1);
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option').locator('mark').first()).toHaveText('kuryente');
  await field.fill('isang taon');
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option')).toHaveCount(1);
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option')).toContainText('isang taon');
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option').locator('.hit-words mark').first()).toHaveText('isang taon');
  await field.fill('mabuhay');
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option')).toHaveCount(2);
  await field.fill('records');
  await expect(dialog.getByRole('group', { name: 'Words inside' })).toBeVisible();
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option')).toHaveCount(2);
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option').first().locator('mark').first()).toHaveText('records');
  await field.fill('4801');
  await expect(dialog.getByRole('group', { name: 'Names' })).toBeVisible();
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option')).toHaveCount(1);
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option')).toContainText('4801');

  await field.fill('cafe');
  await expect(dialog.getByRole('listbox', { name: 'Results' })).toHaveAttribute('aria-busy', 'false');
  await expect(dialog.getByRole('listbox', { name: 'Results' }).getByRole('option')).toHaveCount(1);
  expect((await devCalls(page, 'search')).at(-1)).toEqual({ query: 'cafe' });
  await pressKey(page, 'ArrowDown');
  await pressKey(page, 'Enter');
  const preview = page.getByRole('dialog', { name: /\.jpg$/ });
  await expect(preview).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(preview).toHaveCount(0);
  await expect(field).toBeFocused();
  await pressKey(page, 'Escape');
  await expect(dialog).toHaveCount(0);
  await expect(page.locator('.win')).toBeFocused();

  await pressKey(page, `${mod}+k`);
  await expect(field).toBeVisible();
  await expect(field).toHaveValue('cafe');
  await expect.poll(() => field.evaluate((el) => {
    const input = el as HTMLInputElement;
    return `${input.selectionStart}:${input.selectionEnd}`;
  })).toBe('0:4');
  await pressKey(page, 'Escape');
  await expect(page.locator('.win')).toBeFocused();
});

test('search shows the true total, loads the next page on scroll, moves with arrows and opens one', async ({ page }) => {
  const inbox: InboxSetup[] = Array.from({ length: 35 }, (_, i) => ({
    id: i + 1,
    key: 'warranty',
    overrides: {
      item: `tool ${i + 1}`,
      store: `Shop ${i + 1}`,
      date: `2026-01-${String((i % 28) + 1).padStart(2, '0')}`,
      shelf: 'Warranties',
    },
  }));
  await openApp(page, { shelves: SHELF_COUNTS, inbox });
  await expect(page.locator('.sentence')).toContainText('tool 1');
  const searchButton = page.getByRole('button', { name: /Search/ });
  await searchButton.focus();
  await pressKey(page, 'Enter');
  const dialog = page.getByRole('dialog', { name: 'Search' });
  const field = dialog.getByRole('combobox', { name: 'Search names and words' });
  await expect(field).toBeFocused();
  await field.fill('records');
  await expect(dialog.getByText('35 papers. Arrows to move, Enter to look.')).toBeVisible();
  const rows = dialog.getByRole('listbox', { name: 'Results' }).getByRole('option');
  await expect(rows).toHaveCount(30);
  await expect.poll(() => dialog.locator('.hits').evaluate((el) => el.scrollHeight > el.clientHeight)).toBe(true);
  await expect(rows.first()).toHaveAttribute('aria-selected', 'true');
  await dialog.locator('.hits').evaluate((el) => {
    el.scrollTop = el.scrollHeight;
    el.dispatchEvent(new Event('scroll', { bubbles: true }));
  });
  await expect(rows).toHaveCount(35);
  await expect(rows.first()).toHaveAttribute('aria-selected', 'true');
  const firstActive = await field.getAttribute('aria-activedescendant');
  await pressKey(page, 'ArrowDown');
  await expect(rows.nth(1)).toHaveAttribute('aria-selected', 'true');
  await expect.poll(() => field.getAttribute('aria-activedescendant')).not.toBe(firstActive);
  const active = await field.getAttribute('aria-activedescendant');
  expect(await rows.nth(1).getAttribute('id')).toBe(active);
  await pressKey(page, 'Enter');
  await expect(page.getByRole('dialog', { name: /\.pdf$/ })).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(field).toBeFocused();
  await pressKey(page, 'Escape');
  await expect(dialog).toHaveCount(0);
  // Search was opened from the top bar button, so focus goes back to that button.
  await expect(searchButton).toBeFocused();
});

test('eighty mixed papers load in three parts without moving the selected paper', async ({ page }) => {
  const inbox: InboxSetup[] = [];
  for (let i = 0; i < 5; i += 1) {
    inbox.push({
      id: i + 1,
      key: 'warranty',
      overrides: { store: `Shop ${i + 1}`, item: `dated paper ${i + 1}` },
      view: { date: `2024-03-${String(i + 1).padStart(2, '0')}` },
    });
  }
  for (let i = 0; i < 15; i += 1) {
    inbox.push({
      id: 6 + i,
      key: 'receipt',
      overrides: { store: `Shop ${i + 6}`, item: `named paper ${i + 1}` },
      view: { filename: `March-2024-note-${i + 1}.pdf`, path: `Inbox/March-2024-note-${i + 1}.pdf` },
    });
  }
  for (let i = 0; i < 60; i += 1) {
    inbox.push({
      id: 21 + i,
      key: 'receipt',
      overrides: { store: `Shop ${i + 21}`, item: `page says March 2024 number ${i + 1}` },
    });
  }
  await openApp(page, { shelves: SHELF_COUNTS, inbox });
  await pressKey(page, `${await modKey(page)}+k`);
  const dialog = page.getByRole('dialog', { name: 'Search' });
  const field = dialog.getByRole('combobox', { name: 'Search names and words' });
  await field.fill('March 2024');
  const rows = dialog.getByRole('listbox', { name: 'Results' }).getByRole('option');
  await expect(rows).toHaveCount(30);
  await expect(dialog.getByText('80 papers. Arrows to move, Enter to look.')).toBeVisible();
  await expect(dialog.getByText('Dated Mar 2024 · 5')).toBeVisible();
  await expect(dialog.getByText('Names · 15')).toBeVisible();
  await expect(dialog.getByText('Words inside · 60')).toBeVisible();
  for (let i = 0; i < 25; i += 1) await pressKey(page, 'ArrowDown');
  const selectedId = await rows.nth(25).getAttribute('id');
  expect(selectedId).not.toBeNull();
  const hits = dialog.locator('.hits');
  const loadNext = () => hits.evaluate((el) => {
    el.scrollTop = el.scrollHeight;
  });
  await loadNext();
  await expect(rows).toHaveCount(60);
  await expect(page.locator(`#${selectedId}`)).toHaveAttribute('aria-selected', 'true');
  expect(await rows.nth(25).getAttribute('id')).toBe(selectedId);
  await loadNext();
  await expect(rows).toHaveCount(80);
  await expect(page.locator(`#${selectedId}`)).toHaveAttribute('aria-selected', 'true');
  expect(await rows.nth(25).getAttribute('id')).toBe(selectedId);
  await expect(dialog.getByText('Dated Mar 2024 · 5')).toBeVisible();
  await expect(dialog.getByText('Names · 15')).toBeVisible();
  await expect(dialog.getByText('Words inside · 60')).toBeVisible();
  expect((await devCalls(page, 'search')).slice(-3)).toEqual([
    { query: 'March 2024', typedDate: { from: '2024-03-01', to: '2024-03-31' } },
    { query: 'March 2024', typedDate: { from: '2024-03-01', to: '2024-03-31' }, offset: 30 },
    { query: 'March 2024', typedDate: { from: '2024-03-01', to: '2024-03-31' }, offset: 60 },
  ]);
});

test('search asks one date question and says plainly when a close word was used', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [
      { id: 1, key: 'warranty', view: { date: '2026-03-04' } },
      { id: 2, key: 'receipt' },
    ],
  });
  await pressKey(page, `${await modKey(page)}+k`);
  const dialog = page.getByRole('dialog', { name: 'Search' });
  const field = dialog.getByRole('combobox', { name: 'Search names and words' });
  await field.fill('March 2026');
  await expect(dialog.getByRole('group', { name: 'Dated Mar 2026' })).toBeVisible();
  const rows = dialog.getByRole('listbox', { name: 'Results' }).getByRole('option');
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText('Harbourside');
  await expect(dialog.getByText('1 paper. Arrows to move, Enter to look.')).toBeVisible();
  expect((await devCalls(page, 'search')).at(-1)).toEqual({
    query: 'March 2026',
    typedDate: { from: '2026-03-01', to: '2026-03-31' },
  });
  await field.fill('fenel');
  await expect(dialog.getByText('Nothing has “fenel”. These have “fennel”.')).toBeVisible();
  await expect(dialog.getByText('1 paper. Arrows to move, Enter to look.')).toBeVisible();
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText('Fennel');
});

test('a typed date still finds page words, model numbers and waiting papers', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [
      { id: 1, key: 'warranty', overrides: { store: 'Harbourside', item: 'valid until March 2024' } },
      { id: 2, key: 'receipt', overrides: { store: 'Cobble Cycles', item: 'model 2024-A' } },
      { id: 3, key: 'receipt', overrides: { store: 'Lanternline', item: 'amount 1,2024.00' } },
      // On the desk and not filed yet, with its words read.
      { id: 4, key: 'waiting', overrides: { store: 'Northlight', item: 'waiting page March 2024' }, view: { ocrState: 'done' } },
      {
        id: 5,
        key: 'receipt',
        overrides: { store: 'Quay Lane', item: 'plain note' },
        view: { filename: '2024-03_note.pdf', path: 'Inbox/2024-03_note.pdf', date: '2024-03-15' },
      },
    ],
  });
  await pressKey(page, `${await modKey(page)}+k`);
  const dialog = page.getByRole('dialog', { name: 'Search' });
  const field = dialog.getByRole('combobox', { name: 'Search names and words' });
  const rows = dialog.getByRole('listbox', { name: 'Results' }).getByRole('option');
  await field.fill('2024');
  await expect(rows).toHaveCount(5);
  await expect(rows.filter({ hasText: 'valid until March 2024' })).toHaveCount(1);
  await expect(rows.filter({ hasText: 'model 2024-A' })).toHaveCount(1);
  await expect(rows.filter({ hasText: 'amount 1,2024.00' })).toHaveCount(1);
  await expect(dialog.getByText('5 papers. Arrows to move, Enter to look.')).toBeVisible();
  expect((await devCalls(page, 'search')).at(-1)).toEqual({
    query: '2024',
    typedDate: { from: '2024-01-01', to: '2024-12-31' },
  });
  await field.fill('March 2024');
  await expect(rows).toHaveCount(3);
  await expect(rows.first()).toHaveAttribute('id', 'hit-5');
  await expect(rows.first()).toContainText('15 Mar 2024');
  await expect(rows.filter({ hasText: 'waiting page March 2024' })).toHaveCount(1);
  expect((await devCalls(page, 'search')).at(-1)).toEqual({
    query: 'March 2024',
    typedDate: { from: '2024-03-01', to: '2024-03-31' },
  });
  await field.fill('2024-03');
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toHaveAttribute('id', 'hit-5');
  await expect(rows.first()).toContainText('15 Mar 2024');
});

test('the text of a paper opened from search has the searched words marked and in view', async ({ page }) => {
  await openApp(page, { inbox: [{ id: 1, key: 'warranty' }] });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await pressKey(page, `${await modKey(page)}+k`);
  await page.getByRole('combobox', { name: 'Search names and words' }).fill('records');
  await expect(page.getByRole('listbox', { name: 'Results' })).toHaveAttribute('aria-busy', 'false');
  await expect(page.getByRole('option')).toHaveCount(1);
  await pressKey(page, 'Enter');
  await page.locator('.preview').getByRole('button', { name: 'Show the text' }).click();
  await expect(page.locator('.preview-text mark')).toHaveText('records');
  await expect(page.locator('.preview-text mark')).toBeInViewport();
});
