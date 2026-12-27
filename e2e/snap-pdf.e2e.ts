// Phone Snap and PDF pages together, with both switches on: a photo arrives on the desk,
// Phone Snap closes, PDF pages saves and undoes a copy, and the desk comes back with both papers.
import { expect, test, type Page } from '@playwright/test';
import { auditPage } from './audit';
import { layoutIssues } from './layout';
import { devCalls, openApp, replaceText, SHELF_COUNTS } from './support';

// Both features ship off; this test asks for Phone Snap and PDF pages to be on.
async function switchesOn(page: Page) {
  await page.route(/\/src\/features\/snap\/switch\.ts(?:\?.*)?$/, (route) => route.fulfill({
    status: 200,
    contentType: 'text/javascript',
    body: 'export const PHONE_SNAP = true;\n',
  }));
  await page.route(/\/src\/features\/pdftools\/switch\.ts(?:\?.*)?$/, (route) => route.fulfill({
    status: 200,
    contentType: 'text/javascript',
    body: 'export const PDF_PAGES = true;\n',
  }));
}

test('a Phone Snap photo stays on the desk through saving and undoing PDF pages', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await switchesOn(page);
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }], pageCount: 2 });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.locator('.win')).toBeFocused();

  const snapButton = page.getByRole('button', { name: 'Snap with phone' });
  await expect(snapButton).toBeVisible();
  await snapButton.click();
  const dialog = page.getByRole('dialog', { name: 'Snap with phone' });
  const status = dialog.getByRole('status');
  await expect(dialog).toBeVisible();
  await expect(status).toHaveText('Waiting for your phone…');
  await expect(dialog.getByRole('button', { name: /Done/ })).toBeFocused();

  const inboxBefore = await page.evaluate(() => window.ligpitDev!.inbox());
  const filename = await page.evaluate(() => window.ligpitDev!.snap.arrive());
  expect(filename).toMatch(/^IMG_\d+\.jpg$/);
  await expect(status).toHaveText('1 photo arrived. It is waiting on your desk.', { timeout: 3000 });
  await expect(dialog.getByRole('list', { name: '1 photo arrived' })).toContainText(filename);
  await expect.poll(async () => page.evaluate(() => window.ligpitDev!.inbox().length), { timeout: 3000 })
    .toBe(inboxBefore.length + 1);
  const inboxAfter = await page.evaluate(() => window.ligpitDev!.inbox());
  expect(inboxAfter.slice(0, inboxBefore.length)).toEqual(inboxBefore);
  await expect(page.locator('#pile-title')).toHaveText(/Waiting\s*2/);
  await expect(page.locator('.pile-list li')).toHaveCount(2);

  await dialog.getByRole('button', { name: /Done/ }).click();
  await expect(dialog).toHaveCount(0);
  await expect(snapButton).toBeFocused();
  await expect.poll(async () => page.evaluate(() => window.ligpitDev!.snap.state().active)).toBe(false);
  const closedStarts = (await devCalls(page, 'snap_start')).length;
  const closedStops = (await devCalls(page, 'snap_stop')).length;
  expect(closedStops).toBeGreaterThan(0);

  const rows = page.locator('.pile-list li');
  await rows.nth(1).click();
  await expect(page.locator('.sentence')).toContainText('This is a receipt for the groceries from Fennel & Rye, bought 27 Dec 2026.');
  await expect(page.locator('[data-filename]')).toHaveText(filename);
  await expect(page.locator('.sheet .page')).toHaveAttribute('data-drawn', 'true');
  await rows.nth(0).click();
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.locator('.hint')).toHaveText('Split it, join it, turn or remove pages.');

  await page.getByRole('button', { name: 'PDF pages' }).click();
  await expect(page.getByRole('heading', { name: 'PDF pages' })).toBeVisible();
  await expect(page.getByRole('button', { name: /Turn left/ })).toBeVisible();
  await expect(page.getByRole('heading', { name: /The new file/ })).toContainText('2 pages');
  await replaceText(page, page.getByRole('textbox', { name: /^Name/ }), 'tidy copy', 'Enter');
  await page.getByRole('button', { name: 'Save as a new file' }).click();
  await expect(page.locator('.pdf-done')).toContainText('Saved the new file on your desk');
  await expect(page.locator('.pdf-done')).toContainText('tidy copy.pdf');
  await expect(page.locator('.pdf-done')).toBeFocused();
  const saves = await devCalls(page, 'save_pdfs');
  expect(saves).toHaveLength(1);
  expect(saves[0]).toMatchObject({
    files: [{
      name: 'tidy copy',
      folder: 'Inbox',
      pages: [{ paper: '1', index: 0, turn: 0 }, { paper: '1', index: 1, turn: 0 }],
    }],
  });
  const jobId = saves[0]!.jobId as string;
  expect(typeof jobId).toBe('string');
  expect(await layoutIssues(page)).toEqual([]);
  expect(await auditPage(page)).toEqual([]);

  await page.locator('.pdf-done').getByRole('button', { name: 'Undo' }).click();
  await expect(page.getByText('Undone. The new file is no longer in your folder.')).toBeVisible();
  await expect(page.locator('.pdf-done')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Save as a new file' })).toBeVisible();
  expect(await devCalls(page, 'undo_pdf_save')).toEqual([{ jobId }]);

  await page.getByRole('button', { name: /Back to desk/ }).click();
  await expect(page.locator('.win')).toBeFocused();
  await expect(page.getByRole('button', { name: /File it/ })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'PDF pages' })).toHaveCount(0);
  await expect(dialog).toHaveCount(0);
  await expect(page.locator('#pile-title')).toHaveText(/Waiting\s*2/);
  await expect(page.locator('.pile-list li')).toHaveCount(2);
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.locator('[data-filename]')).toHaveText('2026-03-04_Harbourside_hedge-trimmer-warranty.pdf');
  await expect(page.getByRole('button', { name: 'PDF pages' })).toBeVisible();
  await rows.nth(1).click();
  await expect(page.locator('.sentence')).toContainText('This is a receipt for the groceries from Fennel & Rye, bought 27 Dec 2026.');
  await expect(page.locator('[data-filename]')).toHaveText(filename);
  await expect(page.locator('.sheet .page')).toHaveAttribute('data-drawn', 'true');
  expect(await devCalls(page, 'snap_start')).toHaveLength(closedStarts);
  expect(await devCalls(page, 'snap_stop')).toHaveLength(closedStops);
  expect(await devCalls(page, 'close_pdfs')).toContainEqual({ ids: ['1'] });
  expect(await layoutIssues(page)).toEqual([]);
  expect(await auditPage(page)).toEqual([]);
});
