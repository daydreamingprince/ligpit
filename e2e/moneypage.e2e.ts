// The 0.4 Money page in a browser. The switch in on.ts stays off; this file serves an "on" copy of it to these tests only.
import { expect, test, type Page } from '@playwright/test';
import type { Book, BookPaper } from '../src/features/moneypage/core';
import { auditPage } from './audit';
import { layoutIssues } from './layout';
import { devCalls, openApp, type Setup } from './support';

const paper = (id: number, date: string | null, store: string, totalMinor: string | null, extra: Partial<BookPaper> = {}): BookPaper => ({
  id, date, store, item: 'goods', type: null, docKind: 'receipt', totalMinor, currency: 'PHP', moneyDirection: 'out',
  amountNeedsCheck: false, drawer: 'Receipts', ...extra,
});

const BOOK: Book = {
  today: '2026-12-23',
  papers: [
    paper(1, '2026-11-05', 'Kopi Alon', '30000'),
    paper(2, '2026-12-02', 'Sari Mart Luntian', '247350'),
    paper(3, '2026-12-03', 'Reelbox', '1100', { currency: 'USD' }),
    paper(4, '2026-12-10', 'Hilltop Power', '184000', { docKind: 'bill', drawer: 'Bills' }),
    paper(5, '2026-12-12', 'Hilltop Power', '184000'),
    paper(6, '2026-12-18', 'Corner Hardware Uno', '125000', { currency: null }),
    paper(7, '2026-12-14', 'Barrio Studio', '1850000', { moneyDirection: 'in', docKind: 'unknown' }),
  ],
  doubles: [{ ids: [4, 5], countId: 5, reason: 'Same shop and amount, dates close together.', decision: null }],
  problems: [],
};

const receipt = (page: Page) => page.locator('.mp-rc');
const total = (page: Page, label: string) => receipt(page).locator('.mp-total', { hasText: label }).first().locator('span').last();
const side = (page: Page) => page.getByRole('complementary', { name: 'What is not on the receipt' });

async function openMoney(page: Page, setup: Setup = { book: BOOK }) {
  await page.route(/\/src\/features\/moneypage\/on\.ts(\?.*)?$/, (route) =>
    route.fulfill({ contentType: 'text/javascript', body: 'export const MONEY_PAGE = true;' }));
  // The receipt feeds in over 420 ms; a click during it can land on the row below.
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await openApp(page, setup);
  await page.getByRole('button', { name: 'Money', exact: true }).click();
  await expect(receipt(page)).toBeVisible();
}

/** Focus goes back to a line, and rows settle their height, on the next frame: quicker than a person, not than a test. */
const frames = (page: Page) => page.evaluate(() => new Promise<void>((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))));

const errors: string[] = [];
test.beforeEach(({ page }) => {
  errors.length = 0;
  page.on('pageerror', (error) => errors.push(error.message));
});
test.afterEach(() => expect(errors).toEqual([]));

test('a month and a year add up each currency on its own', async ({ page }) => {
  await openMoney(page);
  await expect(total(page, 'TOTAL PHP *')).toHaveText('₱6,153.50');
  await expect(total(page, 'TOTAL USD')).toHaveText('$11.00');
  await expect(receipt(page)).toContainText('Currencies are never added together.');
  await page.getByRole('button', { name: 'Money in' }).click();
  await expect(total(page, 'TOTAL PHP')).toHaveText('₱18,500.00');
  await page.getByRole('button', { name: 'Spending' }).click();
  await page.getByRole('button', { name: 'Year', exact: true }).click();
  await expect(total(page, '2026 PHP *')).toHaveText('₱6,453.50');
  await expect(total(page, '2026 USD')).toHaveText('$11.00');
  await page.getByRole('button', { name: /^November, ₱300\.00/ }).click();
  await expect(total(page, 'TOTAL PHP')).toHaveText('₱300.00');
});

test('a doubtful paper is settled, counted, and taken back', async ({ page }) => {
  await openMoney(page);
  await side(page).getByRole('button', { name: /Settle them one by one/ }).click();
  const settle = page.getByRole('region', { name: 'Settle Corner Hardware Uno' });
  await settle.getByRole('button', { name: 'Philippine Peso' }).click();
  await settle.getByRole('button', { name: 'Save' }).click();
  await expect(total(page, 'TOTAL PHP *')).toHaveText('₱7,403.50');
  await expect(side(page).getByRole('heading', { name: /not counted/ })).toHaveCount(0);
  await page.getByRole('button', { name: 'Undo' }).click();
  await expect(total(page, 'TOTAL PHP *')).toHaveText('₱6,153.50');
  await expect(side(page).getByRole('heading', { name: '1 paper is not counted' })).toBeVisible();
});

test('a possible double is counted once, and undo asks again', async ({ page }) => {
  await openMoney(page);
  await side(page).getByRole('button', { name: 'Yes, count it once' }).click();
  await expect(total(page, 'TOTAL PHP')).toHaveText('₱4,313.50');
  await expect(receipt(page)).toContainText('One payment, 2 papers');
  await page.keyboard.press('ControlOrMeta+z');
  await expect(total(page, 'TOTAL PHP *')).toHaveText('₱6,153.50');
  await side(page).getByRole('button', { name: 'No, 2 payments' }).click();
  await expect(total(page, 'TOTAL PHP')).toHaveText('₱6,153.50');
  await expect(side(page).getByRole('article', { name: 'Is this one payment?' })).toHaveCount(0);
  expect((await devCalls(page, 'money_decide_double')).map((c) => c.decision)).toEqual(['same', null, 'different']);
});

const BROKEN: Book = { ...BOOK, problems: [{ id: 90, name: 'torn.png', reason: 'damaged' }, { id: 91, name: 'from-later.png', reason: 'newer' }] };

test('unreadable papers are named and the totals are marked not complete', async ({ page }) => {
  await openMoney(page, { book: BROKEN });
  await expect(receipt(page).getByText('Not complete: 2 papers couldn’t be read.')).toHaveCount(2);
  await expect(receipt(page)).toContainText('torn.png: its saved amount is damaged.');
  await expect(side(page)).toContainText('from-later.png');
  await page.getByRole('button', { name: 'Year', exact: true }).click();
  await expect(receipt(page).getByText('Not complete: 2 papers couldn’t be read.')).toHaveCount(2);
});

test('Save CSV sends rows, for the month and the year, and says what was saved', async ({ page }) => {
  await openMoney(page, { book: BROKEN });
  await page.getByRole('button', { name: 'Save CSV' }).click();
  await expect(page.getByText('Saved Ligpit spending 2026-12.csv.').first()).toBeVisible();
  await page.getByRole('button', { name: 'Year', exact: true }).click();
  await page.getByRole('button', { name: 'Save CSV' }).click();
  await expect.poll(async () => (await devCalls(page, 'money_save_csv')).length).toBe(2);
  const [month, year] = (await devCalls(page, 'money_save_csv')) as { suggestedName: string; rows: string[][] }[];
  expect(month!.suggestedName).toBe('Ligpit spending 2026-12.csv');
  expect(month!.rows[0]).toEqual(['Date', 'Shop', 'What', 'Drawer', 'Amount', 'Currency', 'Counted', 'Why not']);
  expect(month!.rows).toContainEqual(['2026-12-02', 'Sari Mart Luntian', 'goods', 'Receipts', '2473.50', 'PHP', 'yes', '']);
  expect(month!.rows).toContainEqual(['2026-12-18', 'Corner Hardware Uno', 'goods', 'Receipts', '1250.00', '', 'no', 'no currency']);
  expect(month!.rows).toContainEqual(['', '', 'torn.png', '', '', '', 'no', 'couldn’t be read']);
  expect(year!.rows.map((r) => r[1])).toContain('Kopi Alon');
});

test('a cancelled Save dialog says nothing, and a failed save says what to do', async ({ page }) => {
  await openMoney(page, { book: BOOK, cancelSave: true });
  await page.getByRole('button', { name: 'Save CSV' }).click();
  await expect.poll(async () => (await devCalls(page, 'money_save_csv')).length).toBe(1);
  await expect(page.getByText(/^Saved /)).toHaveCount(0);
  await page.evaluate(() => window.ligpitDev!.fail('money_save_csv', 'saveFailed'));
  await page.getByRole('button', { name: 'Save CSV' }).click();
  await expect(page.getByText('The CSV couldn’t be saved. Try again.').first()).toBeVisible();
});

const MANY: Book = {
  ...BOOK, doubles: [],
  papers: Array.from({ length: 120 }, (_, i) => paper(100 + i, `2026-12-${String((i % 28) + 1).padStart(2, '0')}`, `Stall ${i}`, '1000')),
};

test('a paper opens and closing it comes back to the same spot', async ({ page }) => {
  await openMoney(page, { book: MANY });
  const feed = page.locator('.mp-feed');
  const line = page.getByRole('button', { name: /^Stall 70,/ });
  await line.scrollIntoViewIfNeeded();
  await frames(page);
  await line.click();
  const before = await feed.evaluate((el) => el.scrollTop);
  await page.getByRole('button', { name: /^Look closer at Stall 70/ }).click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(line).toBeFocused();
  expect(Math.abs((await feed.evaluate((el) => el.scrollTop)) - before)).toBeLessThan(2);
});

test('the keyboard alone does the whole job', async ({ page }) => {
  await openMoney(page);
  await page.keyboard.press('ArrowLeft');
  await expect(total(page, 'TOTAL PHP')).toHaveText('₱300.00');
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('y');
  await expect(total(page, '2026 PHP')).toBeVisible();
  await page.keyboard.press('y');
  await page.keyboard.press('i');
  await expect(total(page, 'TOTAL PHP')).toHaveText('₱18,500.00');
  await page.keyboard.press('i');
  await page.keyboard.press('h');
  await expect(total(page, 'TOTAL PHP')).toHaveText('•••');
  await page.keyboard.press('h');
  await page.keyboard.press('ArrowDown');
  await expect(page.getByRole('button', { name: /^Sari Mart Luntian,/ })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('button', { name: /^Look closer at Sari Mart/ })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('button', { name: /^Sari Mart Luntian,/ })).toBeFocused();
  await frames(page);
  await page.keyboard.press('s');
  const settle = page.getByRole('region', { name: 'Settle Corner Hardware Uno' });
  await expect(settle.getByRole('button', { name: 'Philippine Peso' })).toBeFocused();
  await page.keyboard.press('Enter');
  await settle.getByRole('button', { name: 'Save' }).focus();
  await page.keyboard.press('Enter');
  await expect(total(page, 'TOTAL PHP *')).toHaveText('₱7,403.50');
  await page.keyboard.press('Escape');
  await expect(page.getByRole('group', { name: 'Drawers' })).toBeVisible();
});

for (const theme of ['light', 'dark'] as const) {
  test(`names, contrast and the smallest window at 100% and 200% text, ${theme}`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: theme });
    await page.setViewportSize({ width: 960, height: 640 });
    for (const textSize of [100, 200]) {
      await openMoney(page, { book: BROKEN, textSize });
      const check = async (where: string) => {
        expect(await auditPage(page), `${where} ${textSize}%`).toEqual([]);
        expect(await layoutIssues(page), `${where} ${textSize}%`).toEqual([]);
        await page.screenshot({ path: `${process.env.MONEY_SHOTS ?? test.info().outputDir}/${test.info().project.name}-${theme}-${textSize}-${where}.png` });
      };
      await check('month');
      // The cards beside the receipt keep most of the height; the tools under them scroll.
      const desk = (await page.locator('.mp-desk').boundingBox())!;
      expect((await side(page).boundingBox())!.height).toBeGreaterThan(desk.height * 0.5);
      await page.getByRole('button', { name: /^Sari Mart Luntian,/ }).click();
      await check('paper');
      await page.keyboard.press('Escape');
      await page.keyboard.press('s');
      await check('settle');
      await page.keyboard.press('Escape');
      await page.keyboard.press('y');
      await check('year');
    }
  });
}

test('an empty folder says what to do', async ({ page }) => {
  await openMoney(page, { book: { today: '2026-12-23', papers: [], doubles: [], problems: [] } });
  await expect(receipt(page)).toContainText('Nothing to print yet.');
  await expect(receipt(page)).toContainText('Drop a receipt or bill in this window.');
  await expect(page.getByRole('button', { name: 'Save CSV' })).toHaveCount(0);
  await page.keyboard.press('y');
  await expect(receipt(page).locator('.mp-month')).toHaveCount(12);
  await page.keyboard.press('s');
  await page.keyboard.press('Escape');
  await expect(page.getByRole('group', { name: 'Drawers' })).toBeVisible();
});

test('5,000 papers open and scroll without a stall', async ({ page }, info) => {
  test.setTimeout(120_000);
  const book: Book = {
    ...BOOK, doubles: [],
    papers: Array.from({ length: 5000 }, (_, i) => paper(1000 + i, `2026-12-${String((i % 28) + 1).padStart(2, '0')}`, `Stall ${i}`, String(1000 + i))),
  };
  const started = Date.now();
  await openMoney(page, { book });
  await expect(receipt(page).locator('.mp-line')).toHaveCount(5000, { timeout: 60_000 });
  const opened = Date.now() - started;
  const gaps = await page.locator('.mp-feed').evaluate(async (el) => {
    const frame = () => new Promise<number>((done) => requestAnimationFrame(done));
    const out: number[] = [];
    let last = await frame();
    const step = (el.scrollHeight - el.clientHeight) / 120;
    for (let i = 1; i <= 120; i += 1) {
      el.scrollTop = step * i;
      const now = await frame();
      out.push(now - last);
      last = now;
    }
    return out.sort((a, b) => a - b);
  });
  const median = gaps[60]!;
  const worst = gaps.at(-1)!;
  const key = Date.now();
  await page.keyboard.press('h');
  await expect(total(page, 'TOTAL PHP')).toHaveText('•••', { timeout: 60_000 });
  console.log(`[5000 ${info.project.name}] opened ${opened}ms, scroll frame median ${median.toFixed(1)}ms worst ${worst.toFixed(1)}ms, cover ${Date.now() - key}ms`);
  expect(median).toBeLessThan(50);
  expect(worst).toBeLessThan(250);
});
