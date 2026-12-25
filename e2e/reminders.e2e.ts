// One visit to Coming Up: open it from the desk, pay, undo, put off, correct a date, leave.
import { expect, test } from '@playwright/test';

test('Coming Up: open, paid, undo, later, change a date, Esc', async ({ page }) => {
  await page.goto('/dev.html?scene=due-desk');
  await page.getByRole('button', { name: /Open the list/ }).click();
  await expect(page.getByRole('heading', { name: 'Coming Up' })).toBeVisible();

  const power = page.getByRole('button', { name: /^Northlight power bill/ });
  await page.getByRole('button', { name: 'Paid: Northlight power bill' }).click();
  await expect(power).toHaveCount(0);
  await page.getByRole('button', { name: /Undo/ }).click();
  await expect(power).toBeVisible();

  const kettle = page.getByRole('button', { name: /^Juniper Home kettle warranty/ });
  await expect(kettle).toContainText('Cover ends in 4 days');
  await page.getByRole('button', { name: 'Remind me later: Juniper Home kettle warranty' }).click();
  await page.getByRole('button', { name: /^In 1 week/ }).click();
  await expect(kettle).toHaveCount(0);

  await page.getByRole('button', { name: 'Change the date: Northlight power bill' }).click();
  const soon = await page.evaluate(() => {
    const day = new Date(Date.now() + 2 * 86_400_000);
    return [day.getFullYear(), day.getMonth() + 1, day.getDate()].map((n) => String(n).padStart(2, '0')).join('-');
  });
  await page.getByLabel('Right date', { exact: true }).and(page.locator('input')).fill(soon);
  await page.getByRole('button', { name: 'Save date' }).click();
  await expect(page.getByRole('region', { name: 'Overdue' })).toHaveCount(0);
  await expect(power).toContainText('Due in 2 days');

  await page.keyboard.press('Escape');
  await expect(page.getByRole('heading', { name: 'Coming Up' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: /File it/ })).toBeVisible();
});
