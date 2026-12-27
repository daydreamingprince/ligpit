import { expect, test, type Page } from '@playwright/test';
import { auditPage } from './audit';
import { layoutIssues } from './layout';
import { devCalls, devFail, openApp, pressKey, replaceText, SHELF_COUNTS } from './support';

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
  await expect(page.getByRole('button', { name: 'Save as a new file' })).toBeVisible();
  await expect(page.locator('.pdf-act')).toHaveCount(1);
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
  await expect(page.getByText('This PDF has one page. You can turn it and save a copy.')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Save as a new file' })).toBeVisible();
  expect(await devCalls(page, 'open_pdf')).toContainEqual({ id: '20000' });
  await expectPlainWords(page);
  expect(await layoutIssues(page)).toEqual([]);

  await page.getByRole('button', { name: 'Back to desk' }).click();
  await expect(page.getByRole('heading', { name: 'Your desk is ready.' })).toBeVisible();
  await expect(page.locator('.win')).toBeFocused();
  expect(await devCalls(page, 'close_pdfs')).toContainEqual({ ids: ['20000'] });
});

test('Save shows pages copied, then the saved file, and Undo takes it back', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await switchOn(page);
  await openApp(page, { inbox: [{ id: 1, key: 'warranty' }], pageCount: 3, pdfSaveDelayMs: 200 });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await page.getByRole('button', { name: 'PDF pages' }).click();
  await expect(page.getByRole('button', { name: /Turn left/ })).toBeVisible();
  await replaceText(page, page.getByRole('textbox', { name: /^Name/ }), 'tidy copy', 'Enter');

  await page.getByRole('button', { name: 'Save as a new file' }).click();
  await expect(page.locator('.pdf-act')).toContainText('Saving…');
  const bar = page.getByRole('progressbar', { name: 'Pages copied' });
  await expect(bar).toBeVisible();
  await expect(page.locator('.pdf-act .pdf-note')).toContainText('of 3 pages');
  await expect.poll(async () => bar.evaluate((el) => (el as HTMLProgressElement).value)).toBeGreaterThan(0);

  await expect(page.locator('.pdf-done')).toContainText('Saved the new file on your desk');
  await expect(page.locator('.pdf-done')).toContainText('tidy copy.pdf');
  await expect(page.locator('.pdf-done')).toBeFocused();
  const calls = await devCalls(page, 'save_pdfs');
  expect(calls).toHaveLength(1);
  expect(calls[0]).toMatchObject({
    files: [{
      name: 'tidy copy',
      folder: 'Inbox',
      pages: [{ paper: '1', index: 0, turn: 0 }, { paper: '1', index: 1, turn: 0 }, { paper: '1', index: 2, turn: 0 }],
    }],
  });
  const jobId = calls[0]!.jobId as string;
  expect(typeof jobId).toBe('string');
  expect(await layoutIssues(page)).toEqual([]);
  expect(await auditPage(page)).toEqual([]);

  await page.locator('.pdf-done').getByRole('button', { name: 'Undo' }).click();
  await expect(page.getByText('Undone. The new file is no longer in your folder.')).toBeVisible();
  await expect(page.locator('.pdf-done')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Save as a new file' })).toBeVisible();
  expect(await devCalls(page, 'undo_pdf_save')).toEqual([{ jobId }]);
});

test('a running save can be cancelled and leaves no new file', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await switchOn(page);
  await openApp(page, { inbox: [{ id: 1, key: 'warranty' }], pageCount: 3, pdfSaveDelayMs: 400 });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await page.getByRole('button', { name: 'PDF pages' }).click();
  await expect(page.getByRole('button', { name: /Turn left/ })).toBeVisible();

  await page.getByRole('button', { name: 'Save as a new file' }).click();
  const bar = page.getByRole('progressbar', { name: 'Pages copied' });
  await expect(bar).toBeVisible();
  await page.getByRole('button', { name: /Cancel/ }).click();
  await expect(page.getByRole('alert')).toHaveText('Cancelled. No new file was saved.');
  await expect(page.locator('.pdf-done')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Save as a new file' })).toBeVisible();
  const save = (await devCalls(page, 'save_pdfs'))[0]!;
  expect(await devCalls(page, 'cancel_pdf_job')).toEqual([{ jobId: save.jobId }]);
});

test('a shared-font warning asks first and Save anyway places the checked file', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await switchOn(page);
  await openApp(page, { inbox: [{ id: 1, key: 'warranty' }], pageCount: 2, pdfSaveWarning: true });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await page.getByRole('button', { name: 'PDF pages' }).click();
  await expect(page.getByRole('button', { name: /Turn left/ })).toBeVisible();
  await replaceText(page, page.getByRole('textbox', { name: /^Name/ }), 'tidy copy', 'Enter');

  await page.getByRole('button', { name: 'Save as a new file' }).click();
  const card = page.locator('.pdf-refused');
  await expect(card).toBeVisible();
  await expect(card).toBeFocused();
  await expect(card.getByRole('heading', { name: 'Some letter shapes stay in the file.' })).toBeVisible();
  await expect(card).toContainText('The pages you left out will not be in the new file.');
  await expect(card).toContainText('do not share this file.');
  await expect(page.locator('.pdf-done')).toHaveCount(0);
  const save = (await devCalls(page, 'save_pdfs'))[0]!;
  expect(await devCalls(page, 'place_pdf_save')).toEqual([]);

  await card.getByRole('button', { name: 'Save anyway' }).click();
  await expect(page.locator('.pdf-done')).toContainText('Saved the new file on your desk');
  await expect(page.locator('.pdf-done')).toContainText('tidy copy.pdf');
  expect(await devCalls(page, 'place_pdf_save')).toEqual([{ jobId: save.jobId }]);
  expect(await devCalls(page, 'cancel_pdf_job')).toEqual([]);
  expect(await layoutIssues(page)).toEqual([]);
});

test('a shared-font warning can be cancelled and saves nothing', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await switchOn(page);
  await openApp(page, { inbox: [{ id: 1, key: 'warranty' }], pageCount: 2, pdfSaveWarning: true });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await page.getByRole('button', { name: 'PDF pages' }).click();
  await expect(page.getByRole('button', { name: /Turn left/ })).toBeVisible();

  await page.getByRole('button', { name: 'Save as a new file' }).click();
  const card = page.locator('.pdf-refused');
  await expect(card).toBeVisible();
  const save = (await devCalls(page, 'save_pdfs'))[0]!;
  await card.getByRole('button', { name: 'Cancel' }).click();
  await expect(page.getByRole('alert')).toHaveText('Cancelled. No new file was saved.');
  await expect(page.locator('.pdf-done')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Save as a new file' })).toBeVisible();
  expect(await devCalls(page, 'cancel_pdf_job')).toEqual([{ jobId: save.jobId }]);
  expect(await devCalls(page, 'place_pdf_save')).toEqual([]);
});

test('refusals say what happened and keep the Save button', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await switchOn(page);
  await openApp(page, { inbox: [{ id: 1, key: 'warranty' }], pageCount: 2 });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await page.getByRole('button', { name: 'PDF pages' }).click();
  await expect(page.getByRole('button', { name: /Turn left/ })).toBeVisible();

  await devFail(page, 'save_pdfs', 'diskFull');
  await page.getByRole('button', { name: 'Save as a new file' }).click();
  await expect(page.getByRole('alert')).toHaveText('The disk is full, so nothing was saved. Free some space, then save again.');
  await expect(page.locator('.pdf-done')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Save as a new file' })).toBeVisible();

  await devFail(page, 'save_pdfs', 'removedContentRemains');
  await page.getByRole('button', { name: 'Save as a new file' }).click();
  const refused = page.locator('.pdf-refused');
  await expect(refused.getByRole('heading', { name: 'Nothing was saved' })).toBeVisible();
  await expect(refused).toContainText('Part of a page you left out may still be inside the new file, so Ligpit did not hand it over.');
  await expect(refused).toContainText('Your original has not changed.');
  await refused.getByRole('button', { name: /Back to the pages/ }).click();
  await expect(page.getByRole('button', { name: 'Save as a new file' })).toBeVisible();
  expect(await devCalls(page, 'save_pdfs')).toHaveLength(2);
});

test('an Undo that cannot take the file back says so and keeps it saved', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await switchOn(page);
  await openApp(page, { inbox: [{ id: 1, key: 'warranty' }], pageCount: 2 });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await page.getByRole('button', { name: 'PDF pages' }).click();
  await expect(page.getByRole('button', { name: /Turn left/ })).toBeVisible();
  await replaceText(page, page.getByRole('textbox', { name: /^Name/ }), 'tidy copy', 'Enter');
  await page.getByRole('button', { name: 'Save as a new file' }).click();
  await expect(page.locator('.pdf-done')).toContainText('Saved the new file on your desk');

  await devFail(page, 'undo_pdf_save', 'undoUnavailable');
  await page.locator('.pdf-done').getByRole('button', { name: 'Undo' }).click();
  await expect(page.getByRole('alert')).toHaveText("Couldn't undo. The file has since moved or changed, so it stays where it is.");
  await expect(page.locator('.pdf-done')).toContainText('Saved the new file on your desk');
  await expect(page.locator('.pdf-done').getByRole('button', { name: 'Undo' })).toBeVisible();

  await devFail(page, 'undo_pdf_save', null);
  await page.locator('.pdf-done').getByRole('button', { name: 'Undo' }).click();
  await expect(page.getByText('Undone. The new file is no longer in your folder.')).toBeVisible();
  await expect(page.locator('.pdf-done')).toHaveCount(0);
});
