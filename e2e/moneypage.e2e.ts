// The 0.4 Money page in a browser.
import { expect, test, type Locator, type Page } from '@playwright/test';
import type { Book, BookPaper } from '../src/features/moneypage/core';
import { auditPage } from './audit';
import { layoutIssues } from './layout';
import { readPdf, type PdfDocument } from './pdf';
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

// The receipt feeds in over 420 ms; a click during it can land on the row below.
const calm = (page: Page) => page.emulateMedia({ reducedMotion: 'reduce' });

async function openMoney(page: Page, setup: Setup = { book: BOOK }) {
  await calm(page);
  await openApp(page, setup);
  await page.getByRole('button', { name: 'Money', exact: true }).click();
  await expect(receipt(page)).toBeVisible();
  // The receipt's rows arrive one deferred render after the paper itself.
  await expect(receipt(page)).toContainText('Spending · ');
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

test('the keys card lists Money’s own keys in the page’s words', async ({ page }) => {
  await openMoney(page);
  await page.keyboard.press('?');
  const card = page.getByRole('dialog', { name: 'Keys in Money' });
  await expect(card).toBeVisible();
  for (const words of [
    'In Money', 'Month or year', 'Spending or Money in', 'Cover amounts', 'Settle them one by one',
    'Month or year before', 'Month or year after', 'Move between lines', 'Back to desk', 'Print', 'Undo the last change',
  ]) await expect(card, words).toContainText(words);
  const moneyKey = await card.evaluate((el) => {
    const word = [...el.querySelectorAll('dt')].find((dt) => dt.textContent === 'Money');
    return word?.nextElementSibling?.textContent ?? null;
  });
  expect(moneyKey).toMatch(/^T/);
  expect(moneyKey).not.toContain('R');
  await page.keyboard.press('Escape');
  await expect(card).toHaveCount(0);
});

test('T opens Money from the desk with a paper in front, but not while typing in its word', async ({ page }) => {
  await calm(page);
  await openApp(page, { inbox: [{ id: 1, key: 'receipt' }] });
  await expect(page.getByRole('button', { name: /File it/ })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Money', exact: true })).toHaveAttribute('aria-keyshortcuts', 'T');
  const item = page.getByRole('textbox', { name: 'Item' });
  await item.click();
  await page.keyboard.type('t');
  await expect(item).toBeFocused();
  await expect(page.locator('.money')).toHaveCount(0);
  await page.locator('.win').focus();
  await page.keyboard.press('t');
  await expect(page.locator('.money.mp')).toBeVisible();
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
// A long month with two currencies, a doubtful pair, a waiting paper and unread papers, for the smallest window.
const LONG_BROKEN: Book = {
  ...BROKEN,
  papers: [...BROKEN.papers, paper(8, '2026-12-19', 'Extra Stall One', '1000'), paper(9, '2026-12-20', 'Extra Stall Two', '2000'), paper(10, '2026-12-21', 'Extra Stall Three', '3000')],
};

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

test('Print offers the system dialog, with Cmd or Ctrl and P, only while Money is open', async ({ page }) => {
  await openMoney(page);
  await expect(page.getByRole('button', { name: 'Print' })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Save PDF' })).toHaveCount(0);
  await page.getByRole('button', { name: 'Print' }).click();
  await expect.poll(async () => (await devCalls(page, 'money_print')).length).toBe(1);
  await page.keyboard.press('ControlOrMeta+p');
  await expect.poll(async () => (await devCalls(page, 'money_print')).length).toBe(2);
  await page.getByRole('button', { name: /Cover amounts/ }).click();
  await page.keyboard.press('ControlOrMeta+p');
  await expect(page.getByText('Uncover the amounts first. A printed copy shows them.').first()).toBeVisible();
  expect(await devCalls(page, 'money_print')).toHaveLength(2);
  await page.getByRole('button', { name: /Cover amounts/ }).click();
  await page.evaluate(() => window.ligpitDev!.fail('money_print', 'printFailed'));
  await page.getByRole('button', { name: 'Print' }).click();
  await expect(page.getByText('The receipt couldn’t be printed. Try again.').first()).toBeVisible();
  await expect.poll(async () => (await devCalls(page, 'money_print')).length).toBe(3);
  await page.keyboard.press('Escape');
  await expect(receipt(page)).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+p');
  await page.waitForTimeout(150);
  expect(await devCalls(page, 'money_print')).toHaveLength(3);
});

const PAPER_SIZE = { A4: [595.28, 841.89], Letter: [612, 792] } as const;
const MARGIN = 12 * 72 / 25.4; // The @page margin the receipt sets.
// Lines wrap to the sheet width; the words are the same.
const flat = (doc: PdfDocument) => doc.text.replace(/\s+/g, ' ');

const printPdf = async (page: Page, format: 'A4' | 'Letter') =>
  readPdf(await page.pdf({ format, printBackground: true }));

function expectPaper(doc: PdfDocument, format: 'A4' | 'Letter') {
  const [width, height] = PAPER_SIZE[format];
  expect(doc.pages.length).toBeGreaterThan(0);
  for (const sheet of doc.pages) {
    expect(Math.abs(sheet.width - width), `width of ${format}`).toBeLessThan(1);
    expect(Math.abs(sheet.height - height), `height of ${format}`).toBeLessThan(1);
  }
}

function expectBlackOnWhite(doc: PdfDocument) {
  for (const sheet of doc.pages) {
    for (const run of sheet.runs) {
      expect(run.color, run.text).toBe('0,0,0');
      expect(run.x).toBeGreaterThanOrEqual(MARGIN - 1);
      expect(run.top).toBeGreaterThanOrEqual(MARGIN - 1);
      expect(run.top).toBeLessThan(sheet.height - MARGIN + 1);
    }
  }
  for (const shade of doc.colors) expect(shade === '0,0,0' || shade === '1,1,1', `ink ${shade}`).toBe(true);
}

const UI_CHROME = [
  'Back to desk', 'Cover amounts', 'Month', 'Year', 'Money in', 'Group the month', 'Every paper',
  'Keep a copy', 'Save CSV', 'Print', 'Search', 'Add files', 'Keys', 'What is not on the receipt',
  'Settle them one by one', 'By drawer', 'By shop',
];

// The month's non-counted papers and the year's undated note both print.
const PRINT_BOOK: Book = {
  ...BOOK,
  papers: [...BOOK.papers, paper(8, null, 'Undated Stall', '500')],
};

for (const format of ['A4', 'Letter'] as const) {
  test(`prints only the shown month and year receipt, black on white, on ${format}`, async ({ page, browserName }) => {
    test.skip(browserName !== 'chromium', 'PDF output is Chromium only');
    // Dark mode proves the print colours come from the sheet, not the window.
    await page.emulateMedia({ colorScheme: 'dark' });
    await openMoney(page, { book: PRINT_BOOK });
    await page.emulateMedia({ colorScheme: 'dark', reducedMotion: 'reduce' });
    const monthDoc = await printPdf(page, format);
    const month = flat(monthDoc);
    expectPaper(monthDoc, format);
    expectBlackOnWhite(monthDoc);
    expect(month).toContain('Spending · December 2026');
    expect(month).toContain('Sari Mart Luntian');
    expect(month).toContain('₱6,153.50');
    expect(month).toContain('$11.00');
    expect(month).toContain('Currencies are never added together.');
    expect(month).toContain('* A payment may be in this twice. It is counted each time until you answer.');
    expect(month).toContain('2 papers are not counted');
    expect(month).toContain('Corner Hardware Uno');
    expect(month).toContain('No currency');
    expect(month).toContain('Undated Stall');
    expect(month).toContain('No date');
    for (const chrome of UI_CHROME) expect(month, chrome).not.toContain(chrome);

    await page.getByRole('button', { name: 'Year', exact: true }).click();
    await expect(total(page, '2026 PHP *')).toBeVisible();
    const yearDoc = await printPdf(page, format);
    const year = flat(yearDoc);
    expectPaper(yearDoc, format);
    expectBlackOnWhite(yearDoc);
    expect(year).toContain('Spending · 2026');
    expect(year).toContain('January');
    expect(year).toContain('December');
    expect(year).toContain('2026 PHP *');
    expect(year).toContain('2026 USD');
    expect(year).toContain('* A payment may be in this twice.');
    expect(year).toContain('Currencies are never added together.');
    expect(year).toContain('1 paper is not counted. Open a month to settle them.');
    expect(year).toContain('1 paper has no date, so no month.');
    for (const chrome of UI_CHROME) expect(year, chrome).not.toContain(chrome);
  });
}

const pad3 = (n: number) => String(n).padStart(3, '0');
const printName = (i: number) => {
  const mark = pad3(i);
  if (i === 10) return `R${mark} ${'words on a long market stall sign '.repeat(4).trim()} E${mark}`;
  if (i === 200) return `R${mark}${'x'.repeat(180)}E${mark}`;
  return `Stall R${mark} E${mark}`;
};
const PRINT_MANY: Book = {
  today: '2026-12-23',
  papers: Array.from({ length: 300 }, (_, i) => paper(1000 + i, '2026-12-05', printName(i), String(100 + i), { currency: 'USD' })),
  doubles: [],
  problems: [],
};

for (const format of ['A4', 'Letter'] as const) {
  test(`300 rows break between rows and wrap long shop names, on ${format}`, async ({ page, browserName }) => {
    test.skip(browserName !== 'chromium', 'PDF output is Chromium only');
    await openMoney(page, { book: PRINT_MANY });
    const doc = await printPdf(page, format);
    expectPaper(doc, format);
    expectBlackOnWhite(doc);
    expect(doc.pages.length).toBeGreaterThan(2);
    expect(doc.text).toContain('Made from 300 papers in your folder.');
    expect(doc.text).toContain('$748.50');
    const printed = flat(doc);
    const printedAt = (needle: string) => printed.indexOf(needle);
    expect(printedAt('TOTAL USD'), 'top total prints first').toBeGreaterThanOrEqual(0);
    expect(printedAt('300 papers counted.'), 'count prints under the total').toBeGreaterThan(printedAt('TOTAL USD'));
    expect(printedAt('Compared with November'), 'comparison prints above the papers').toBeGreaterThan(printedAt('300 papers counted.'));
    expect(printedAt('Stall R000 E000'), 'papers print after the comparison').toBeGreaterThan(printedAt('Compared with November'));
    const pagesWith = (needle: string) => doc.pages.flatMap((sheet, at) => (sheet.text.includes(needle) ? [at] : []));
    let previous = 0;
    for (let i = 0; i < 300; i += 1) {
      const mark = pad3(i);
      const amount = `$${Math.floor((100 + i) / 100)}.${String((100 + i) % 100).padStart(2, '0')}`;
      const start = pagesWith(`R${mark}`);
      const end = pagesWith(`E${mark}`);
      const money = pagesWith(amount);
      const places = [...new Set([...start, ...end, ...money])];
      expect(places, `row ${i} (${amount})`).toHaveLength(1);
      expect(start, `row ${i} start once`).toHaveLength(1);
      expect(end, `row ${i} end once`).toHaveLength(1);
      expect(money, `row ${i} amount once`).toHaveLength(1);
      expect(places[0]!, `row ${i} stays in order`).toBeGreaterThanOrEqual(previous);
      previous = places[0]!;
    }
    expect(previous).toBeGreaterThan(0);
    for (const i of [10, 200]) {
      const mark = pad3(i);
      const sheet = doc.pages.find((candidate) => candidate.text.includes(`R${mark}`))!;
      const first = sheet.lines.find((line) => line.text.includes(`R${mark}`))!;
      const last = sheet.lines.find((line) => line.text.includes(`E${mark}`))!;
      expect(first, `row ${i} has a start line`).toBeTruthy();
      expect(last, `row ${i} has an end line`).toBeTruthy();
      expect(last.top - first.top, `row ${i} wraps`).toBeGreaterThan(2.5);
    }
  });
}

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
  await expect(page.getByRole('button', { name: /^Reelbox,/ })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('button', { name: /^Look closer at Reelbox/ })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('button', { name: /^Reelbox,/ })).toBeFocused();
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
      await openMoney(page, { book: LONG_BROKEN, textSize });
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

test('first use with no filed amounts says what to do', async ({ page }) => {
  await openMoney(page, { book: { today: '2026-12-23', papers: [], doubles: [], problems: [] } });
  await expect(receipt(page)).toContainText('Spending · December 2026');
  await expect(receipt(page)).toContainText('Nothing to print yet.');
  await expect(receipt(page)).toContainText('Drop a receipt or bill in this window. It prints here once it’s filed.');
  await expect(receipt(page)).not.toContainText('Not complete');
  await expect(receipt(page).locator('.mp-line')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Save CSV' })).toHaveCount(0);
  await page.keyboard.press('y');
  await expect(receipt(page).locator('.mp-month')).toHaveCount(12);
  await page.keyboard.press('y');
  await expect(receipt(page)).toContainText('Nothing to print yet.');
  await page.keyboard.press('s');
  await page.keyboard.press('Escape');
  await expect(page.getByRole('group', { name: 'Drawers' })).toBeVisible();
});

test('first use with one amount shows its month and year', async ({ page }) => {
  const ONE: Book = {
    today: '2026-12-23',
    papers: [paper(1, '2026-12-21', 'Kopi Alon', '28500')],
    doubles: [],
    problems: [],
  };
  await openMoney(page, { book: ONE });
  await expect(receipt(page)).toContainText('From papers you filed. Nothing else.');
  await expect(receipt(page)).toContainText('Made from 1 paper in your folder.');
  await expect(receipt(page)).toContainText('No counted papers in November.');
  await expect(receipt(page)).not.toContainText('Nothing to print yet.');
  await expect(receipt(page).locator('.mp-line')).toHaveCount(1);
  await expect(page.getByRole('button', { name: /^Kopi Alon,/ })).toContainText('₱285.00');
  await expect(total(page, 'TOTAL PHP')).toHaveText('₱285.00');
  await expect(page.getByRole('button', { name: 'Save CSV' })).toBeVisible();
  await page.getByRole('button', { name: 'Year', exact: true }).click();
  await expect(receipt(page).locator('.mp-month')).toHaveCount(12);
  await expect(total(page, '2026 PHP')).toHaveText('₱285.00');
  await expect(page.getByRole('button', { name: /^December, ₱285\.00, 1 paper/ })).toBeVisible();
  await page.getByRole('button', { name: /^December, ₱285\.00, 1 paper/ }).click();
  await expect(total(page, 'TOTAL PHP')).toHaveText('₱285.00');
});

test('first use with only unread papers says so and does not call the folder empty', async ({ page }) => {
  const UNREAD_ONLY: Book = {
    today: '2026-12-23',
    papers: [],
    doubles: [],
    problems: [
      { id: 90, name: 'torn.png', reason: 'damaged' },
      { id: 91, name: 'from-later.png', reason: 'newer' },
      { id: 92, name: 'locked.pdf', reason: 'unread' },
    ],
  };
  await openMoney(page, { book: UNREAD_ONLY });
  await expect(receipt(page)).toContainText('Not complete: 3 papers couldn’t be read.');
  await expect(receipt(page)).toContainText('No papers dated December 2026.');
  await expect(receipt(page)).toContainText('torn.png: its saved amount is damaged.');
  await expect(receipt(page)).toContainText('from-later.png: saved by a newer Ligpit. Update Ligpit to count it.');
  await expect(receipt(page)).toContainText('locked.pdf: it couldn’t be opened.');
  await expect(receipt(page)).not.toContainText('Nothing to print yet.');
  await expect(receipt(page).locator('.mp-line')).toHaveCount(0);
  const waiting = side(page).getByRole('region', { name: '3 papers couldn’t be read' });
  await expect(waiting).toBeVisible();
  await expect(waiting).toContainText('The totals may not be complete.');
  await expect(waiting).toContainText('torn.png');
  await expect(waiting).toContainText('from-later.png');
  await expect(waiting).toContainText('locked.pdf');
  await expect(page.getByRole('button', { name: 'Save CSV' })).toHaveCount(0);
  await page.getByRole('button', { name: 'Year', exact: true }).click();
  await expect(receipt(page).locator('.mp-month')).toHaveCount(12);
  await expect(receipt(page)).toContainText('Not complete: 3 papers couldn’t be read.');
  await expect(receipt(page)).not.toContainText('Nothing to print yet.');
  await expect(total(page, 'Ligpit')).toHaveText('0.00');
});

test('5,000 papers show the total, the count and the comparison at the top without scrolling', async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1200, height: 780 });
  const book: Book = {
    ...BOOK, doubles: [],
    papers: Array.from({ length: 5000 }, (_, i) => paper(1000 + i, `2026-12-${String((i % 28) + 1).padStart(2, '0')}`, `Stall ${i}`, String(1000 + i))),
  };
  await openMoney(page, { book });
  const rc = receipt(page);
  await expect(rc.locator('.mp-line')).toHaveCount(5000, { timeout: 60_000 });
  await frames(page);
  await expect(rc.locator('.mp-line').first()).toHaveAttribute('data-line', 'paper:1000');
  await expect(rc.locator('.mp-line').first()).toBeFocused();
  await expect(total(page, 'TOTAL PHP')).toHaveText('₱174,975.00');
  const counted = rc.getByText('5,000 papers counted.', { exact: true });
  const compared = rc.getByRole('heading', { name: 'Compared with November' });
  const comparedNote = rc.getByText('No counted papers in November.', { exact: true });
  await expect(rc.locator('.mp-total', { hasText: 'TOTAL PHP' }).first()).toBeVisible();
  await expect(counted).toBeVisible();
  await expect(compared).toBeVisible();
  await expect(comparedNote).toBeVisible();
  const feed = page.locator('.mp-feed');
  const feedBox = (await feed.boundingBox())!;
  expect(await feed.evaluate((el) => el.scrollTop)).toBe(0);
  const inside = async (where: string, locator: Locator) => {
    const box = await locator.boundingBox();
    expect(box, where).not.toBeNull();
    expect(box!.x, where).toBeGreaterThanOrEqual(feedBox.x - 0.5);
    expect(box!.y, where).toBeGreaterThanOrEqual(feedBox.y - 0.5);
    expect(box!.x + box!.width, where).toBeLessThanOrEqual(feedBox.x + feedBox.width + 0.5);
    expect(box!.y + box!.height, where).toBeLessThanOrEqual(feedBox.y + feedBox.height + 0.5);
  };
  await inside('top total', rc.locator('.mp-total', { hasText: 'TOTAL PHP' }).first());
  await inside('paper count', counted);
  await inside('comparison heading', compared);
  await inside('comparison line', comparedNote);
  expect(await feed.evaluate((el) => el.scrollTop)).toBe(0);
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
  // Ligpit draws with WebKit on a Mac and Chromium on Windows: those two keep the strict limit.
  // Chromium on a Mac is no Ligpit anyone has, and GitHub's Mac draws it without a graphics card.
  const notAnApp = process.platform === 'darwin' && info.project.name === 'chromium';
  expect(median).toBeLessThan(notAnApp ? 100 : 50);
  expect(worst).toBeLessThan(250);
});

test('5,000 papers over six years open, change month, show a year and settle', async ({ page }, info) => {
  test.setTimeout(120_000);
  const months = [
    '2021-01', '2021-02', '2021-03', '2021-04', '2021-05', '2021-06', '2021-07', '2021-08', '2021-09', '2021-10', '2021-11', '2021-12',
    '2022-01', '2022-02', '2022-03', '2022-04', '2022-05', '2022-06', '2022-07', '2022-08', '2022-09', '2022-10', '2022-11', '2022-12',
    '2023-01', '2023-02', '2023-03', '2023-04', '2023-05', '2023-06', '2023-07', '2023-08', '2023-09', '2023-10', '2023-11', '2023-12',
    '2024-01', '2024-02', '2024-03', '2024-04', '2024-05', '2024-06', '2024-07', '2024-08', '2024-09', '2024-10', '2024-11', '2024-12',
    '2025-01', '2025-02', '2025-03', '2025-04', '2025-05', '2025-06', '2025-07', '2025-08', '2025-09', '2025-10', '2025-11', '2025-12',
    '2026-01', '2026-02', '2026-03', '2026-04', '2026-05', '2026-06', '2026-07', '2026-08', '2026-09', '2026-10', '2026-11',
  ];
  const counts = new Map<string, number>();
  const papers: BookPaper[] = [
    ...Array.from({ length: 400 }, (_, i) => {
      counts.set('2026-12', 400);
      return paper(5000 + i, `2026-12-${String((i % 28) + 1).padStart(2, '0')}`, i === 399 ? 'Settling Stall' : `December Stall ${i}`,
        i === 399 ? '4242' : String(1000 + i), i === 399 ? { currency: null } : {});
    }),
    ...Array.from({ length: 4600 }, (_, i) => {
      const month = months[i % months.length]!;
      counts.set(month, (counts.get(month) ?? 0) + 1);
      return paper(6000 + i, `${month}-${String((i % 28) + 1).padStart(2, '0')}`, `Old Stall ${i}`, String(1000 + i));
    }),
  ];
  const book: Book = { today: '2026-12-23', papers, doubles: [], problems: [] };
  const time = async (event: 'click' | 'keydown', work: () => Promise<void>) => {
    await page.evaluate((kind) => {
      const w = window as unknown as { __moneyMark?: number };
      w.__moneyMark = undefined;
      window.addEventListener(kind, () => {
        if (w.__moneyMark === undefined) w.__moneyMark = performance.now();
      }, { capture: true, once: true });
    }, event);
    await work();
    await frames(page);
    return page.evaluate(() => Math.round(performance.now() - (window as unknown as { __moneyMark: number }).__moneyMark));
  };
  const wait = (fn: () => boolean) => page.waitForFunction<boolean>(fn, undefined, { polling: 'raf' });
  await calm(page);
  await openApp(page, { book });
  const open = await time('click', async () => {
    await page.getByRole('button', { name: 'Money', exact: true }).click();
    await wait(() => (document.querySelector('.mp-rc')?.textContent ?? '').includes('Spending · December 2026')
      && document.querySelectorAll('.mp-rc .mp-line').length === 400);
  });
  await expect(receipt(page)).toContainText('Spending · December 2026');
  await expect(receipt(page).locator('.mp-line')).toHaveCount(400);
  const previous = await time('keydown', async () => {
    await page.keyboard.press('ArrowLeft');
    await page.waitForFunction((n) => (document.querySelector('.mp-rc')?.textContent ?? '').includes('Spending · November 2026')
      && document.querySelectorAll('.mp-rc .mp-line').length === n, counts.get('2026-11')!, { polling: 'raf' });
  });
  await expect(receipt(page)).toContainText('Spending · November 2026');
  await expect(receipt(page).locator('.mp-line')).toHaveCount(counts.get('2026-11')!);
  const nextMonth = await time('keydown', async () => {
    await page.keyboard.press('ArrowRight');
    await wait(() => (document.querySelector('.mp-rc')?.textContent ?? '').includes('Spending · December 2026')
      && document.querySelectorAll('.mp-rc .mp-line').length === 400);
  });
  await expect(receipt(page)).toContainText('Spending · December 2026');
  await expect(receipt(page).locator('.mp-line')).toHaveCount(400);
  const year = await time('keydown', async () => {
    await page.keyboard.press('y');
    await wait(() => (document.querySelector('.mp-rc')?.textContent ?? '').includes('Spending · 2026')
      && document.querySelectorAll('.mp-rc .mp-month').length === 12
      && [...document.querySelectorAll('.mp-rc .mp-total')].some((el) => el.textContent?.includes('2026 PHP')));
  });
  await expect(receipt(page).locator('.mp-month')).toHaveCount(12);
  await expect(total(page, '2026 PHP')).toBeVisible();
  await time('keydown', async () => {
    await page.keyboard.press('y');
    await wait(() => (document.querySelector('.mp-rc')?.textContent ?? '').includes('Spending · December 2026')
      && document.querySelectorAll('.mp-rc .mp-line').length === 400);
  });
  await expect(receipt(page).locator('.mp-line')).toHaveCount(400);
  const before = (await total(page, 'TOTAL PHP').textContent())!;
  const settleOpen = await time('keydown', async () => {
    await page.keyboard.press('s');
    await wait(() => document.querySelector('[aria-label="Settle Settling Stall"]') !== null);
  });
  const settle = page.getByRole('region', { name: 'Settle Settling Stall' });
  await expect(settle).toBeVisible();
  await settle.getByRole('button', { name: 'Philippine Peso' }).click();
  const settleSave = await time('click', async () => {
    await settle.getByRole('button', { name: 'Save' }).click();
    await page.waitForFunction((old) => document.querySelector('[aria-label="Settle Settling Stall"]') === null
      && [...document.querySelectorAll('.mp-rc .mp-total')].some((el) => el.textContent?.startsWith('TOTAL PHP') && el.lastElementChild?.textContent !== old)
      && document.querySelectorAll('.mp-rc .mp-line').length === 400
      && !(document.querySelector('.mp-side')?.textContent ?? '').includes('not counted'), before, { polling: 'raf' });
  });
  await expect(settle).toHaveCount(0);
  await expect(total(page, 'TOTAL PHP')).not.toHaveText(before);
  await expect(side(page).getByRole('heading', { name: /not counted/ })).toHaveCount(0);
  await expect(receipt(page).locator('.mp-line')).toHaveCount(400);
  console.log(`[5000 six years ${info.project.name}] open ${open}ms, month moves ${previous}/${nextMonth}ms, year ${year}ms, settle open ${settleOpen}ms save ${settleSave}ms`);
  for (const [where, ms] of Object.entries({ open, previous, nextMonth, year, settleOpen, settleSave })) {
    expect(ms, where).toBeLessThan(2000);
  }
});
