import { expect, test } from '@playwright/test';
import {
  devCalls, devFail, devHold, devRelease, openApp, pressKey, SHELF_COUNTS,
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

  const reread = dialog.locator('.preview-text').getByRole('button', { name: 'Try reading again' });
  await expect(reread).toBeVisible();
  await devHold(page, 'read_again');
  await reread.click();
  await expect(dialog.locator('.preview-text .preview-now')).toHaveText('Waiting to be read…');
  await expect(dialog.locator('.preview-text pre')).toContainText('Harbourside');
  await expect(reread).toHaveCount(0);
  await expect(dialog.locator('.preview-text pre')).toBeFocused();
  await devRelease(page, 'read_again');
  await expect(dialog.locator('.preview-text').getByRole('button', { name: 'Try reading again' })).toBeVisible();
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
  await expect(page.getByRole('dialog').locator('.preview-text').getByRole('button', { name: 'Try reading again' })).toBeVisible();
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
  await expect(page.getByRole('dialog').locator('.preview-stage .page')).toHaveAccessibleName('Locked PDF');
  await page.getByRole('dialog').getByRole('button', { name: 'Show the text' }).click();
  await expect(page.getByRole('dialog').locator('.preview-text')).toContainText('This PDF needs its password, so Ligpit hasn’t read its text.');
  await pressKey(page, 'Escape');
  await expect(page.locator('.win')).toBeFocused();
});
