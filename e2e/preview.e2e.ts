import { expect, test } from '@playwright/test';
import {
  devCalls, devFail, devHold, devRelease, openApp, pretend, pressKey, SHELF_COUNTS,
} from './support';

test('the large view zooms, turns pages, shows the text, reads again and returns focus', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [{ id: 1, key: 'warranty' }],
    pageCount: 3,
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.locator('.win')).toBeFocused();
  await pressKey(page, ' ');

  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole('heading', { level: 1 })).toHaveText('IMG_4801.pdf');
  await expect(dialog.getByText('Page 1 of 3')).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Previous page' })).toBeDisabled();
  await expect(dialog.getByRole('button', { name: 'Next page' })).toBeEnabled();

  const paper = dialog.locator('.preview-turn .page');
  await expect(paper).toHaveAttribute('data-drawn', 'true');
  const width100 = (await paper.boundingBox())!.width;
  await dialog.getByRole('button', { name: 'Zoom in' }).click();
  await expect(dialog.getByText('150%', { exact: true })).toBeVisible();
  await expect.poll(async () => (await paper.boundingBox())!.width).toBeGreaterThan(width100);
  await dialog.getByRole('button', { name: 'Zoom in' }).click();
  await expect(dialog.getByText('200%', { exact: true })).toBeVisible();
  await dialog.getByRole('button', { name: 'Zoom in' }).click();
  await expect(dialog.getByText('300%', { exact: true })).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Zoom in' })).toBeDisabled();
  await expect.poll(() => dialog.evaluate((el) => el.contains(document.activeElement))).toBe(true);
  await pressKey(page, '-');
  await expect(dialog.getByText('200%', { exact: true })).toBeVisible();
  await pressKey(page, '0');
  await expect(dialog.getByText('100%', { exact: true })).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Zoom out' })).toBeDisabled();

  await dialog.getByRole('button', { name: 'Next page' }).click();
  await expect(dialog.getByText('Page 2 of 3')).toBeVisible();
  await pressKey(page, 'ArrowRight');
  await expect(dialog.getByText('Page 3 of 3')).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Next page' })).toBeDisabled();
  await expect.poll(() => dialog.evaluate((el) => el.contains(document.activeElement))).toBe(true);
  await pressKey(page, 'ArrowLeft');
  await expect(dialog.getByText('Page 2 of 3')).toBeVisible();

  await dialog.getByRole('button', { name: 'Show the text' }).click();
  await expect(dialog.getByRole('button', { name: 'Hide the text' })).toHaveAttribute('aria-expanded', 'true');
  const textPanel = dialog.locator('.preview-text');
  await expect(textPanel.getByRole('heading', { name: 'Text' })).toBeVisible();
  await expect(textPanel.locator('pre')).toContainText('Harbourside');
  await expect(textPanel.locator('pre')).toContainText('Keep this for your records.');
  await textPanel.getByRole('button', { name: 'Copy all' }).click();
  await expect(textPanel.locator('p.fine[role="status"]')).toHaveText(/Text copied\.|Selected\. Press/);
  await dialog.getByRole('button', { name: 'Hide the text' }).click();
  await expect(textPanel).toHaveCount(0);
  await dialog.getByRole('button', { name: 'Show the text' }).click();
  await expect(dialog.locator('.preview-text pre')).toContainText('Harbourside');

  await dialog.getByRole('button', { name: 'Turn right' }).click();
  await expect.poll(async () => devCalls(page, 'rotate_file')).toEqual([{ id: 1, clockwise: true }]);
  await expect.poll(() => dialog.locator('.preview-turn').evaluate((el) => (el as HTMLElement).style.rotate)).toBe('0deg');
  await dialog.getByRole('button', { name: 'Turn left' }).click();
  await expect.poll(async () => (await devCalls(page, 'rotate_file')).length).toBe(2);
  await expect.poll(() => dialog.locator('.preview-turn').evaluate((el) => (el as HTMLElement).style.rotate)).toBe('0deg');

  await devFail(page, 'rotate_file', 'metadataFailed');
  await dialog.getByRole('button', { name: 'Turn right' }).click();
  await expect(dialog.getByRole('alert')).toContainText('This turn couldn’t be saved. Your file is unchanged.');
  await dialog.getByRole('button', { name: 'Dismiss' }).click();
  await expect(dialog.getByRole('alert')).toHaveCount(0);
  await devFail(page, 'rotate_file', null);

  const reread = dialog.locator('.preview-text').getByRole('button', { name: 'Read it again' });
  await expect(reread).toBeVisible();
  await devHold(page, 'read_again');
  await reread.click();
  await expect(dialog.locator('.preview-text .preview-now')).toHaveText('Waiting to be read…');
  await expect(dialog.locator('.preview-text pre')).toContainText('Harbourside');
  await expect(reread).toHaveCount(0);
  await expect(dialog.locator('.preview-text pre')).toBeFocused();
  await devRelease(page, 'read_again');
  await expect(dialog.locator('.preview-text').getByRole('button', { name: 'Read it again' })).toBeVisible();
  await expect(dialog.locator('.preview-text .preview-now')).toHaveCount(0);
  await expect(dialog.locator('.preview-text pre')).toContainText('Harbourside');
  expect(await devCalls(page, 'read_again')).toEqual([{ id: 1 }]);

  await pressKey(page, 'Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await expect(page.locator('.win')).toBeFocused();
});

test('the preview explains locked, unreadable and no-text papers', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [
      { id: 1, key: 'unreadable' },
      { id: 2, key: 'noText' },
      { id: 3, key: 'locked' },
    ],
  });
  await expect(page.locator('.sentence')).toContainText('Ligpit couldn’t read this page.');
  await pressKey(page, ' ');
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.getByRole('dialog').getByRole('button', { name: 'Show the text' }).click();
  await expect(page.getByRole('dialog').locator('.preview-text')).toContainText('Ligpit couldn’t read this page.');
  await expect(page.getByRole('dialog').locator('.preview-text').getByRole('button', { name: 'Read it again' })).toBeVisible();
  await pressKey(page, 'Escape');

  await pressKey(page, 'j');
  await expect(page.locator('.sentence')).toContainText('No words were found on this one.');
  await pressKey(page, ' ');
  await page.getByRole('dialog').getByRole('button', { name: 'Show the text' }).click();
  await expect(page.getByRole('dialog').locator('.preview-text')).toContainText('No words were found on this one.');
  await pressKey(page, 'Escape');

  await pressKey(page, 'j');
  await expect(page.locator('.sentence')).toContainText('This PDF needs its password');
  await expect(page.locator('.sheet .page')).toHaveAccessibleName('Locked PDF');
  await pressKey(page, ' ');
  // A locked file has no page or text to show, so the view says why and offers neither.
  await expect(page.getByRole('dialog').locator('.preview-stage')).toContainText('This PDF needs its password');
  await expect(page.getByRole('dialog').getByRole('button', { name: 'Show the text' })).toHaveCount(0);
  await pressKey(page, 'Escape');
  await expect(page.locator('.win')).toBeFocused();
});

test('a paper that has gone says so and keeps only Close', async ({ page }) => {
  await openApp(page, { inbox: [{ id: 1, key: 'warranty' }] });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await devFail(page, 'get_file', 'notFound');
  await page.locator('button.sheet').click();
  const preview = page.locator('.preview');
  await expect(preview).toContainText('This file isn’t here any more. It may have been moved or renamed.');
  await expect(preview.getByRole('button')).toHaveCount(1);
  await expect(preview.getByRole('button', { name: /Close/ })).toBeVisible();
});

test('a very long receipt keeps a readable width and scrolls', async ({ page }) => {
  await openApp(page, { inbox: [{ id: 1, key: 'longReceipt' }] });
  await page.locator('button.sheet').click();
  const paper = page.locator('.preview-stage .page');
  await expect.poll(async () => (await paper.boundingBox())?.width ?? 0).toBeGreaterThan(300);
  await expect.poll(() => page.locator('.preview-stage').evaluate((el) => el.scrollHeight > el.clientHeight)).toBe(true);
});

test('a very long receipt is asked for with enough pixels, up to the engine limit', async ({ page }) => {
  await openApp(page, { inbox: [{ id: 1, key: 'longReceipt' }] });
  await page.locator('button.sheet').click();
  await expect.poll(async () => (await devCalls(page, 'get_page_image')).some((a) => Number(a.maxPx) > 1800)).toBe(true);
  for (const args of await devCalls(page, 'get_page_image')) expect(Number(args.maxPx)).toBeLessThanOrEqual(3500);
});

test('an ordinary page is never asked for as a huge picture', async ({ page }) => {
  await openApp(page, { inbox: [{ id: 1, key: 'warranty' }] });
  await page.locator('button.sheet').click();
  await expect(page.locator('.preview-stage .page[data-drawn="true"]')).toBeVisible();
  for (const args of await devCalls(page, 'get_page_image')) expect(Number(args.maxPx)).toBeLessThanOrEqual(1800);
});

test('a file that vanishes under an open drawer is said to be gone, by name', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS });
  await page.locator('[data-shelf="Receipts"]').click();
  const rows = page.getByRole('option');
  await expect(page.locator('.shelf-paper .page')).toHaveAttribute('data-drawn', 'true');
  await devFail(page, 'get_page_image', 'fileMissing');
  await pressKey(page, 'ArrowDown');
  await expect(page.locator('.shelf-paper').getByRole('img', { name: 'File not found' })).toBeVisible();
  const title = await rows.nth(1).locator('b').textContent();
  await devFail(page, 'get_file', 'notFound');
  await pressKey(page, 'Enter');
  const preview = page.locator('.preview');
  await expect(preview).toContainText('This file isn’t here any more.');
  await expect(preview.locator('h1')).toContainText(title!.split(', ')[1]!.replaceAll(' ', '-'));
});

for (const computer of ['mac', 'windows'] as const) {
  test(`a locked PDF says it needs its password and offers only Remove and Close on ${computer}`, async ({ page }) => {
    await pretend(page, computer);
    await openApp(page, { inbox: [{ id: 1, key: 'locked' }] });
    await page.locator('button.sheet').click();
    const preview = page.locator('.preview');
    await expect(preview).toContainText('This PDF needs its password');
    await expect(preview.getByRole('button')).toHaveCount(2);
    await expect(preview.getByRole('button', { name: /Remove/ })).toBeVisible();
    await expect(preview.getByRole('button', { name: /Close/ })).toBeVisible();
  });
}

test('one page has no page controls, and a waiting paper is on your desk', async ({ page }) => {
  await openApp(page, { inbox: [{ id: 1, key: 'warranty' }] });
  await page.locator('button.sheet').click();
  const preview = page.locator('.preview');
  await expect(preview.getByRole('button', { name: 'Zoom in' })).toBeVisible();
  await expect(preview.getByRole('button', { name: /(next|previous) page/i })).toHaveCount(0);
  await expect(preview).not.toContainText('Page 1 of 1');
  await expect(preview.locator('.preview-name')).toContainText('On your desk');
  await expect(preview).not.toContainText('Inbox');
});
