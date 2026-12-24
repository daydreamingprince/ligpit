import { expect, test } from '@playwright/test';
import { auditPage, type AuditIssue } from './audit';
import { openApp, pressKey, SHELF_COUNTS } from './support';

async function check(page: import('@playwright/test').Page, label: string, issues: AuditIssue[]) {
  for (const issue of await auditPage(page)) issues.push({ ...issue, selector: `${label}: ${issue.selector}` });
}

test('all main screens have names, valid roles and readable contrast in light and dark', async ({ page }) => {
  const issues: AuditIssue[] = [];
  await openApp(page, {
    shelves: SHELF_COUNTS,
    inbox: [
      { id: 1, key: 'warranty' },
      { id: 2, key: 'receipt' },
    ],
  });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await check(page, 'desk light', issues);

  const chip = page.locator('.say .chip');
  await chip.focus();
  await pressKey(page, 'Enter');
  await expect(page.getByRole('menu', { name: 'Choose a drawer' })).toBeVisible();
  await check(page, 'drawer menu light', issues);
  await pressKey(page, 'Escape');

  await page.locator('[data-shelf="Warranties"]').click();
  await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
  await expect(page.locator('.filed')).toBeVisible();
  await check(page, 'open drawer light', issues);
  await pressKey(page, 'Escape');

  const search = page.getByRole('button', { name: /Search/ });
  await search.focus();
  await pressKey(page, 'Enter');
  const field = page.getByRole('dialog', { name: 'Search' }).getByRole('combobox', { name: 'Search names and words' });
  await field.fill('records');
  await expect(page.getByRole('dialog', { name: 'Search' }).getByRole('option').first()).toBeVisible();
  await check(page, 'search light', issues);
  await field.fill('no-such-paper');
  await expect(page.getByRole('dialog', { name: 'Search' }).getByText(/No papers match/)).toBeVisible();
  await check(page, 'search empty light', issues);
  await pressKey(page, 'Escape');

  const sheet = page.locator('button.sheet');
  await sheet.focus();
  await pressKey(page, 'Enter');
  const preview = page.getByRole('dialog');
  await preview.getByRole('button', { name: 'Show the text' }).click();
  await expect(preview.locator('.preview-text pre')).toContainText('Harbourside');
  await check(page, 'preview light', issues);
  await pressKey(page, 'Escape');

  await page.getByRole('button', { name: 'About Ligpit' }).click();
  await expect(page.getByRole('dialog', { name: 'Ligpit' })).toBeVisible();
  await check(page, 'about light', issues);
  await page.getByRole('button', { name: 'What’s new' }).click();
  await expect(page.getByRole('dialog', { name: 'What’s new' })).toBeVisible();
  await expect(page.getByRole('dialog', { name: 'What’s new' }).getByRole('heading', { name: 'What’s new' })).toBeVisible();
  await check(page, 'whats new light', issues);
  await pressKey(page, 'Escape');
  await pressKey(page, 'Escape');

  await page.emulateMedia({ colorScheme: 'dark' });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await check(page, 'desk dark', issues);
  await page.locator('[data-shelf="Warranties"]').click();
  await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
  await expect(page.locator('.filed')).toBeVisible();
  await check(page, 'open drawer dark', issues);
  await pressKey(page, 'Escape');
  await page.getByRole('button', { name: /Search/ }).focus();
  await pressKey(page, 'Enter');
  await page.getByRole('combobox', { name: 'Search names and words' }).fill('records');
  await expect(page.getByRole('dialog', { name: 'Search' }).getByRole('option').first()).toBeVisible();
  await check(page, 'search dark', issues);
  await pressKey(page, 'Escape');
  await page.getByRole('button', { name: 'About Ligpit' }).click();
  await expect(page.getByRole('dialog', { name: 'Ligpit' })).toBeVisible();
  await check(page, 'about dark', issues);
  await pressKey(page, 'Escape');

  expect(issues).toEqual([]);
});

test('first run and the missing folder screen have names, valid roles and readable contrast', async ({ page, context }) => {
  const issues: AuditIssue[] = [];
  await openApp(page, { status: { state: 'noVault', vault: null } });
  await expect(page.getByRole('heading', { name: 'Where should Ligpit keep your files?' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Continue' })).toBeEnabled();
  await check(page, 'first run', issues);

  await page.emulateMedia({ colorScheme: 'dark' });
  await check(page, 'first run dark', issues);

  const missing = await context.newPage();
  await openApp(missing, { status: { state: 'missing', code: 'vaultMissing' } });
  await expect(missing.getByRole('heading', { name: 'Ligpit can’t find your folder.' })).toBeVisible();
  await check(missing, 'missing folder', issues);
  await missing.emulateMedia({ colorScheme: 'dark' });
  await check(missing, 'missing folder dark', issues);
  await missing.close();
  expect(issues).toEqual([]);
});

test('the accessibility audit catches a missing name, a wrong role and low contrast', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }] });
  await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  await page.evaluate(() => {
    const bad = document.createElement('div');
    bad.innerHTML = '<button id="bad-name"></button><div id="bad-role" role="made-up-role">x</div><p id="bad-contrast" style="color: rgb(200, 200, 200); background: rgb(255, 255, 255); font-size: 12px">faint words</p>';
    document.body.appendChild(bad);
  });
  const issues = await auditPage(page);
  expect(issues.some((issue) => issue.kind === 'name' && issue.selector.includes('bad-name'))).toBe(true);
  expect(issues.some((issue) => issue.kind === 'role' && issue.selector.includes('bad-role'))).toBe(true);
  expect(issues.some((issue) => issue.kind === 'contrast' && issue.selector.includes('bad-contrast'))).toBe(true);
});
