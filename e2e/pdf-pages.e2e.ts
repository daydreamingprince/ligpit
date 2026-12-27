import { expect, test, type Page } from '@playwright/test';
import { auditPage } from './audit';
import { layoutIssues } from './layout';
import { devCalls, openApp, pressKey, SHELF_COUNTS } from './support';

// The app ships with the PDF pages switch off; this test asks for it on.
async function switchOn(page: Page) {
  await page.route(/\/src\/features\/pdftools\/switch\.ts(\?.*)?$/, (route) =>
    route.fulfill({ contentType: 'text/javascript', body: 'export const PDF_PAGES = true;' }),
  );
}

async function expectPlainWords(page: Page) {
  const text = await page.locator('.win').innerText();
  expect(text).not.toMatch(/Oops|Uh oh|Failed!|!/);
  expect(text).not.toMatch(/\bsafe\b|\bsecure\b/i);
}

test('a PDF on the desk opens PDF pages, and Back to desk closes them', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await switchOn(page);
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }], pageCount: 3 });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');

  const entry = page.getByRole('button', { name: 'PDF pages' });
  await expect(entry).toBeVisible();
  await expect(page.locator('.hint')).toHaveText('Split it, join it, turn or remove pages.');
  await entry.click();

  await expect(page.getByRole('heading', { name: 'PDF pages' })).toBeVisible();
  await expect(page.getByRole('heading', { name: /The new file/ })).toBeVisible();
  await expect(page.getByRole('button', { name: /Page 1 of 3/ })).toBeVisible();
  await expect(page.getByRole('button', { name: /Page 3 of 3/ })).toBeVisible();
  await expect(page.getByRole('button', { name: /Save/ })).toHaveCount(0);
  await expect(page.locator('.pdf-act')).toHaveCount(0);
  expect(await devCalls(page, 'list_pdfs')).not.toEqual([]);
  expect(await devCalls(page, 'open_pdf')).toContainEqual({ id: '1' });
  await expectPlainWords(page);
  expect(await layoutIssues(page)).toEqual([]);
  expect(await auditPage(page)).toEqual([]);

  // The desk's own shortcuts stay out of the way while PDF pages has the screen.
  await pressKey(page, 'ControlOrMeta+k');
  await expect(page.getByRole('dialog', { name: 'Search' })).toHaveCount(0);

  await page.getByRole('button', { name: /Back to desk/ }).click();
  await expect(page.getByRole('button', { name: /File it/ })).toBeVisible();
  await expect(page.locator('.win')).toBeFocused();
  expect(await devCalls(page, 'close_pdfs')).toContainEqual({ ids: ['1'] });
});

test('Escape and choosing other papers close PDF pages in turn', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await switchOn(page);
  await openApp(page, {
    shelves: [[0, null], [0, null], [0, null], [0, null], [0, null], [0, null]],
    inbox: [{ id: 1, key: 'warranty' }, { id: 2, key: 'bill' }],
    pageCount: 2,
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await page.getByRole('button', { name: 'PDF pages' }).click();
  await expect(page.getByRole('button', { name: /Turn left/ })).toBeVisible();

  await page.getByRole('button', { name: 'Choose other papers' }).click();
  await expect(page.getByRole('heading', { name: 'Which papers?' })).toBeVisible();
  expect(await devCalls(page, 'close_pdfs')).toContainEqual({ ids: ['1'] });
  await expect(page.locator('.win')).toBeFocused();
  await expect(page.locator('.pdf-papers canvas')).toHaveCount(0);

  await page.locator('.pdf-paper').nth(1).click();
  await page.getByRole('button', { name: 'Lay out the pages' }).click();
  await expect(page.getByRole('button', { name: /Turn left/ })).toBeVisible();
  await expect(page.getByRole('heading', { name: /The new file/ })).toContainText('4 pages');
  await pressKey(page, 'Escape');
  await expect(page.getByRole('heading', { name: 'Which papers?' })).toBeVisible();
  await pressKey(page, 'Escape');
  await expect(page.getByRole('button', { name: /File it/ })).toBeVisible();
  await expect(page.locator('.win')).toBeFocused();
});

test('a filed PDF preview opens PDF pages and closes the paper on the way back', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await switchOn(page);
  await openApp(page, {
    shelves: [[0, null], [1, '2026-11-02_Juniper-Home_kettle-warranty.pdf'], [0, null], [0, null], [0, null], [0, null]],
  });
  await expect(page.getByRole('heading', { name: 'Your desk is ready.' })).toBeVisible();
  await page.getByRole('button', { name: /^Open Warranties/ }).click();
  await page.getByRole('button', { name: /Look closer at/ }).click();

  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Show in folder' })).toHaveCount(0);
  await dialog.getByRole('button', { name: 'PDF pages' }).click();

  await expect(page.getByRole('heading', { name: 'PDF pages' })).toBeVisible();
  await expect(page.getByRole('button', { name: /Turn left/ })).toBeVisible();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(page.getByRole('button', { name: /Save/ })).toHaveCount(0);
  expect(await devCalls(page, 'open_pdf')).toContainEqual({ id: '20000' });
  await expectPlainWords(page);
  expect(await layoutIssues(page)).toEqual([]);

  await page.getByRole('button', { name: 'Back to desk' }).click();
  await expect(page.getByRole('heading', { name: 'Your desk is ready.' })).toBeVisible();
  await expect(page.locator('.win')).toBeFocused();
  expect(await devCalls(page, 'close_pdfs')).toContainEqual({ ids: ['20000'] });
});
