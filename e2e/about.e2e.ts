import { expect, test } from '@playwright/test';
import {
  devCalls, devFail, devFiled, openApp, pressKey, SHELF_COUNTS,
} from './support';

test('About and What’s new show their words, links, focus loops and return focus', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [{ id: 1, key: 'warranty' }],
    whatsNew: 'three',
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  const wordmark = page.getByRole('button', { name: 'About Ligpit' });
  await wordmark.click();
  const about = page.getByRole('dialog', { name: 'Ligpit' });
  await expect(about).toBeVisible();
  await expect(about.getByRole('heading', { name: 'Ligpit' })).toBeVisible();
  await expect(about).toContainText('Version 0.1.0');
  await expect(about).toContainText('Free and open source, GPL-3.0-or-later');
  const letter = about.locator('.about-letter');
  await expect(letter).toContainText('Salamat for using Ligpit.');
  await expect(letter).toContainText("I'm glad it helped.");
  await expect(about).toContainText('https://github.com/sponsors/daydreamingprince');
  await expect(about).toContainText('https://github.com/daydreamingprince/ligpit');
  const close = about.getByRole('button', { name: /Close/ });
  await expect(close).toBeFocused();
  await pressKey(page, 'Shift+Tab');
  await expect(about.getByRole('button', { name: 'See the source' })).toBeFocused();
  await pressKey(page, 'Tab');
  await expect(close).toBeFocused();

  await about.getByRole('button', { name: 'Support Ligpit' }).click();
  await expect.poll(async () => devCalls(page, 'open_link')).toEqual([{ link: 'support' }]);
  await about.getByRole('button', { name: 'See the source' }).click();
  await expect.poll(async () => devCalls(page, 'open_link')).toEqual([{ link: 'support' }, { link: 'source' }]);
  await devFail(page, 'open_link', 'openFailed');
  await about.getByRole('button', { name: 'Support Ligpit' }).click();
  await expect(about.getByRole('alert')).toHaveText("Couldn't open your browser. You can copy the address.");
  await devFail(page, 'open_link', null);
  await about.getByRole('button', { name: 'See the source' }).click();
  await expect(about.getByRole('alert')).toHaveCount(0);

  const newsButton = about.getByRole('button', { name: 'What’s new' });
  await newsButton.click();
  const news = page.getByRole('dialog', { name: 'What’s new' });
  await expect(news).toBeVisible();
  await expect(news.getByRole('heading', { name: 'What’s new' })).toBeVisible();
  await expect(news).toContainText('You have version 0.1.0');
  const back = news.getByRole('button', { name: /About/ });
  await expect(back).toBeFocused();
  const newest = news.getByRole('button', { name: /Version 0\.3\.0/ });
  const older = news.getByRole('button', { name: /Version 0\.2\.0/ });
  await expect(newest).toHaveAttribute('aria-expanded', 'true');
  await expect(older).toHaveAttribute('aria-expanded', 'false');
  await older.click();
  await expect(older).toHaveAttribute('aria-expanded', 'true');
  await expect(news.getByText('Sample: amounts on receipts.')).toBeVisible();
  await news.getByRole('button', { name: /Known problems/ }).first().click();
  await expect(news.getByRole('heading', { name: 'Known problems' }).first()).toBeFocused();
  await news.locator('details summary').first().click();
  await expect(news.locator('details').first()).toContainText('Sample: see the notes (https://example.com/notes) for details.');

  await pressKey(page, 'Escape');
  await expect(news).toHaveCount(0);
  await expect(newsButton).toBeFocused();
  await pressKey(page, 'Escape');
  await expect(about).toHaveCount(0);
  await expect(wordmark).toBeFocused();
  expect(await devFiled(page)).toEqual([]);
});

test('What’s new lists the bundled changelog', async ({ page }) => {
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [{ id: 1, key: 'warranty' }],
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await page.getByRole('button', { name: 'About Ligpit' }).click();
  await page.getByRole('button', { name: 'What’s new' }).click();
  const news = page.getByRole('dialog', { name: 'What’s new' });
  await expect(news.getByRole('heading', { name: 'What’s new' })).toBeVisible();
  await expect(news).toContainText('You have version 0.1.0');
  await expect(news.getByRole('heading', { level: 2, name: /^Version 0\.1\.0/ })).toBeVisible();
  await expect(news).toContainText('Salamat for trying it.');
});
