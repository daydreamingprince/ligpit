import { expect, test, type Page } from '@playwright/test';
import { auditPage } from './audit';
import { layoutIssues } from './layout';
import {
  openApp, pressKey, pretend, SHELF_COUNTS,
} from './support';

const STEPS = [100, 115, 130, 150, 175, 200] as const;
const SIZES = [[960, 640], [1024, 640], [1200, 780], [1440, 900]] as const;
const PLACES = ['desk', 'shelves', 'codes', 'coming'] as const;

type Kind = (typeof PLACES)[number];

async function openPlace(page: Page, kind: Kind, textSize: number) {
  const setup: Parameters<typeof openApp>[1] = {
    shelves: SHELF_COUNTS,
    inbox: [{ id: 1, key: 'warranty' }],
    textSize,
  };
  if (kind === 'codes') {
    setup.place = 'codes';
    setup.codes = true;
  }
  await openApp(page, setup);
  if (kind === 'coming') {
    await pressKey(page, 'u');
    await expect(page.locator('.placehead h1')).toHaveText('Coming Up');
  } else if (kind === 'shelves') {
    await page.locator('[data-shelf="Warranties"]').click();
    await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
  } else if (kind === 'codes') {
    await expect(page.locator('.placehead h1')).toHaveText('QR codes');
  } else {
    await expect(page.locator('.sentence')).toContainText('hedge trimmer');
  }
  await page.evaluate(() => Promise.all(document.getAnimations().filter((a) => a.effect!.getTiming().iterations !== Infinity).map((a) => a.finished.catch(() => {}))));
}

const topState = (page: Page) =>
  page.evaluate(() => {
    const top = document.querySelector<HTMLElement>('.top')!;
    const version = top.querySelector<HTMLElement>('.about-name-version')!;
    const button = top.querySelector<HTMLButtonElement>('.about-name')!;
    const style = version ? getComputedStyle(version) : null;
    const rect = (el: Element) => {
      const box = el.getBoundingClientRect();
      return { left: box.left, top: box.top, right: box.right, bottom: box.bottom, width: box.width, height: box.height };
    };
    const children = [...top.children].map((el) => ({ cls: typeof el.className === 'string' ? el.className : '', ...rect(el) }));
    return {
      versionPresent: Boolean(version),
      versionVisible: Boolean(style && style.display !== 'none' && version.getClientRects().length > 0 && rect(version).width > 0),
      versionRect: version ? rect(version) : null,
      buttonRect: button ? rect(button) : null,
      children,
      topScrollWidth: top.scrollWidth,
      topClientWidth: top.clientWidth,
      hiddenWords: [...top.querySelectorAll<HTMLElement>('.tb-word, .wide, .size-now')]
        .filter((el) => getComputedStyle(el).display === 'none')
        .map((el) => `${el.className}:${(el.textContent ?? '').trim()}`),
    };
  });

const topbarOverlaps = (page: Page) =>
  page.evaluate(() => {
    const top = document.querySelector<HTMLElement>('.top')!;
    const items = [...top.querySelectorAll<HTMLElement>('button, .places')].filter((el) => {
      const box = el.getBoundingClientRect();
      return box.width > 0 && box.height > 0 && getComputedStyle(el).display !== 'none';
    });
    const overlaps: string[] = [];
    for (let i = 0; i < items.length; i += 1) {
      for (let j = i + 1; j < items.length; j += 1) {
        if (items[j]!.contains(items[i]!) || items[i]!.contains(items[j]!)) continue;
        const a = items[i]!.getBoundingClientRect();
        const b = items[j]!.getBoundingClientRect();
        const overlapX = Math.min(a.right, b.right) - Math.max(a.left, b.left);
        const overlapY = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
        if (overlapX > 0.5 && overlapY > 0.5) overlaps.push(`${items[i]!.className} overlaps ${items[j]!.className}`);
      }
    }
    return overlaps;
  });

const versionContrast = (page: Page) =>
  page.evaluate(() => {
    const parse = (value: string) => {
      const m = value.match(/^rgba?\(([^)]+)\)$/);
      if (!m) return null;
      const parts = m[1]!.trim().split(/[\s,/]+/).filter(Boolean).map(Number);
      return { r: parts[0]!, g: parts[1]!, b: parts[2]!, a: parts[3] ?? 1 };
    };
    const channel = (value: number) => {
      const n = value / 255;
      return n <= 0.03928 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4;
    };
    const lum = (c: { r: number; g: number; b: number }) => 0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b);
    const version = document.querySelector<HTMLElement>('.about-name-version')!;
    const fg = parse(getComputedStyle(version).color)!;
    const top = document.querySelector<HTMLElement>('.top')!;
    const bg = parse(getComputedStyle(top).backgroundColor)!;
    const a = lum(fg);
    const b = lum(bg);
    return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
  });

test('the version stands beside the name in one button and opens About', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }] });
  const button = page.locator('.about-name');
  await expect(button).toHaveCount(1);
  await expect(button).toHaveAttribute('aria-haspopup', 'dialog');
  const number = button.locator('.about-name-version');
  await expect(number).toBeVisible();
  const shown = (await number.textContent())!.trim();
  expect(shown).toMatch(/\d+\.\d+\.\d+/);
  await expect(button).toHaveAttribute('aria-label', `About Ligpit, version ${shown}`);
  await expect(page.getByRole('button', { name: `About Ligpit, version ${shown}` })).toHaveCount(1);
  await number.click();
  await expect(page.getByRole('dialog', { name: 'Ligpit' })).toBeVisible();
  await expect(page.locator('.about-version')).toHaveText(`Version ${shown}`);
  await pressKey(page, 'Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(button).toBeFocused();
});

test('first run and the missing folder show the name alone', async ({ page }) => {
  for (const setup of [{ status: { state: 'noVault' as const, vault: null } }, { status: { state: 'missing' as const, code: 'vaultMissing' } }]) {
    await openApp(page, setup);
    await expect(page.locator('.top > .word')).toHaveText('Ligpit');
    await expect(page.locator('.about-name')).toHaveCount(0);
    await expect(page.locator('.about-name-version')).toHaveCount(0);
    expect(await layoutIssues(page)).toEqual([]);
  }
});

test('the number uses the quiet mono look, one baseline and no decoration', async ({ page }) => {
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }] });
  const number = page.locator('.about-name-version');
  await expect(number).toBeVisible();
  const shown = (await number.textContent())!.trim();
  await page.locator('.about-name').click();
  const aboutVersion = page.locator('.about-version');
  await expect(aboutVersion).toHaveText(`Version ${shown}`);
  expect(await number.evaluate((el) => getComputedStyle(el).fontFamily)).toBe(await aboutVersion.evaluate((el) => getComputedStyle(el).fontFamily));
  const look = await number.evaluate((el) => {
    const style = getComputedStyle(el);
    const root = getComputedStyle(document.documentElement);
    return {
      fontSize: style.fontSize,
      token: root.getPropertyValue('--text-xs').trim(),
      color: style.color,
      secondary: root.getPropertyValue('--color-ink-secondary').trim(),
      background: style.backgroundColor,
      border: style.borderTopWidth,
      animation: style.animationName,
      transition: style.transitionDuration,
      verticalAlign: style.verticalAlign,
      letterSpacing: style.letterSpacing,
      position: style.position,
    };
  });
  expect(look.fontSize).toBe('12px');
  expect(look.token).toBe('0.75rem');
  expect(look.color).toBe('rgb(110, 102, 91)');
  expect(look.secondary.toLowerCase()).toBe('#6e665b');
  expect(look.background).toBe('rgba(0, 0, 0, 0)');
  expect(look.border).toBe('0px');
  expect(look.animation).toBe('none');
  expect(look.transition).toBe('0s');
  expect(look.verticalAlign).toBe('baseline');
  expect(look.letterSpacing).toBe('normal');
  expect(look.position).toBe('static');
  const mark = page.locator('.about-name-mark');
  await expect(mark).toBeVisible();
  const markBox = await mark.evaluate((el) => {
    const box = el.getBoundingClientRect();
    return { left: box.left, right: box.right, width: box.width, height: box.height, background: getComputedStyle(el).backgroundColor };
  });
  expect(markBox.width).toBe(7);
  expect(markBox.height).toBe(7);
  expect(markBox.background).toBe('rgb(178, 76, 50)');
  const around = await number.evaluate((el) => {
    const button = el.closest('button')!;
    const text = button.firstChild!;
    const range = document.createRange();
    range.selectNodeContents(text);
    const textBox = range.getBoundingClientRect();
    const markBox = button.querySelector('.about-name-mark')!.getBoundingClientRect();
    const numberBox = el.getBoundingClientRect();
    return { textRight: textBox.right, markLeft: markBox.left, markRight: markBox.right, numberLeft: numberBox.left };
  });
  expect(around.markLeft).toBeGreaterThanOrEqual(around.textRight);
  expect(around.numberLeft).toBeGreaterThanOrEqual(around.markRight);
  expect(around.markLeft - around.textRight).toBeLessThan(4);
  const gap = around.numberLeft - around.markRight;
  expect(gap).toBeGreaterThanOrEqual(6);
  expect(gap).toBeLessThanOrEqual(8.5);
  const biggerGap = await number.evaluate((el) => {
    const root = document.documentElement;
    const before = root.style.fontSize;
    root.style.fontSize = '150%';
    const grown = Number.parseFloat(getComputedStyle(el).marginLeft);
    root.style.fontSize = before;
    return grown;
  });
  expect(biggerGap).toBeGreaterThan(gap + 1);
});

for (const [width, height] of SIZES) {
  for (const computer of ['mac', 'windows'] as const) {
    test(`every place and text size holds at ${width} wide with ${computer} shortcuts, with the number shown or gone`, async ({ page }) => {
      test.setTimeout(120_000);
      await pretend(page, computer);
      await page.setViewportSize({ width, height });
      await openApp(page, {
        shelves: SHELF_COUNTS,
        inbox: [{ id: 1, key: 'warranty' }],
        textSize: 100,
      });
      await expect(page.locator('.sentence')).toContainText('hedge trimmer');
      await page.evaluate(() => document.fonts.ready);
      const issues: string[] = [];

      const check = async (textSize: number, kind: Kind) => {
        for (const issue of [...(await layoutIssues(page)), ...(await topbarOverlaps(page))]) {
          issues.push(`${textSize}% ${kind}: ${issue}`);
        }
        const state = await topState(page);
        if (state.topScrollWidth > state.topClientWidth + 1) issues.push(`${textSize}% ${kind}: top bar sideways scroll`);
        if (!state.versionPresent) issues.push(`${textSize}% ${kind}: version missing`);
        if (state.versionVisible) {
          if (state.hiddenWords.length) issues.push(`${textSize}% ${kind}: version shown after words hid: ${state.hiddenWords.join(', ')}`);
          const b = state.buttonRect!;
          const v = state.versionRect!;
          if (v.left < b.left - 0.5 || v.right > b.right + 0.5 || v.top < b.top - 0.5 || v.bottom > b.bottom + 0.5) {
            issues.push(`${textSize}% ${kind}: version outside its button`);
          }
        } else if (state.versionRect && state.versionRect.width !== 0) {
          issues.push(`${textSize}% ${kind}: hidden version still has width ${state.versionRect.width}`);
        } else {
          const moved = await page.evaluate(() => {
            const top = document.querySelector('.top')!;
            const version = top.querySelector('.about-name-version')!;
            const parent = version.parentElement!;
            const children = [...top.children].map((el) => el.getBoundingClientRect());
            version.remove();
            const after = [...top.children].map((el) => el.getBoundingClientRect());
            parent.append(version);
            return Math.max(...children.map((box, i) => {
              const next = after[i]!;
              return Math.max(Math.abs(box.x - next.x), Math.abs(box.y - next.y), Math.abs(box.width - next.width), Math.abs(box.height - next.height));
            }));
          });
          if (moved !== 0) issues.push(`${textSize}% ${kind}: hidden number changed layout by ${moved}px`);
        }
      };

      const settle = () => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));

      for (const textSize of STEPS) {
        await page.evaluate((size) => {
          document.documentElement.style.fontSize = size === 100 ? '' : `${size}%`;
        }, textSize);
        await settle();
        await check(textSize, 'desk');

        await page.locator('[data-shelf="Warranties"]').click();
        await expect(page.getByRole('heading', { name: 'Warranties', exact: true })).toBeVisible();
        await check(textSize, 'shelves');
        await pressKey(page, 'Escape');
        await expect(page.locator('.sentence')).toContainText('hedge trimmer');

        await page.locator('.top [data-place="codes"]').click();
        await expect(page.locator('.placehead h1')).toHaveText('QR codes');
        await check(textSize, 'codes');
        await pressKey(page, 'Escape');
        await expect(page.locator('.sentence')).toContainText('hedge trimmer');

        await page.locator('.top [data-place="coming"]').click();
        await expect(page.locator('.placehead h1')).toHaveText('Coming Up');
        await check(textSize, 'coming');
        await pressKey(page, 'Escape');
        await expect(page.locator('.sentence')).toContainText('hedge trimmer');
      }
      expect(issues).toEqual([]);
    });
  }
}

test('the number goes before the first button word disappears', async ({ page }) => {
  await pretend(page, 'windows');
  await page.setViewportSize({ width: 1120, height: 780 });
  await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }], textSize: 100 });
  await expect(page.locator('.about-name-version')).toBeHidden();
  for (const selector of ['.top .wide', '.top .tb-word', '.top .size-now']) {
    await expect(page.locator(selector).first()).toBeVisible();
  }
  await page.setViewportSize({ width: 1153, height: 780 });
  await expect(page.locator('.about-name-version')).toBeVisible();
  for (const selector of ['.top .wide', '.top .tb-word', '.top .size-now']) {
    await expect(page.locator(selector).first()).toBeVisible();
  }
  await page.evaluate(() => {
    document.querySelector('.about-name-version')!.textContent = '0.10.12';
  });
  expect(await layoutIssues(page)).toEqual([]);
  expect(await topbarOverlaps(page)).toEqual([]);
});

test('the long version fits and showing only takes the free space after the name', async ({ page }) => {
  for (const computer of ['mac', 'windows'] as const) {
    await pretend(page, computer);
    for (const [width, height, textSize] of [[1200, 780, 100], [1440, 900, 100], [1440, 900, 115]] as const) {
      await page.setViewportSize({ width, height });
      await openPlace(page, 'coming', textSize);
      await page.evaluate(() => {
        const version = document.querySelector('.about-name-version')!;
        version.textContent = '0.10.12';
      });
      await expect(page.locator('.about-name-version')).toBeVisible();
      expect(await layoutIssues(page)).toEqual([]);
      expect(await topbarOverlaps(page)).toEqual([]);
      const moved = await page.evaluate(() => {
        const top = document.querySelector('.top')!;
        const version = top.querySelector<HTMLElement>('.about-name-version')!;
        const box = (el: Element) => {
          const b = el.getBoundingClientRect();
          return { x: b.x, y: b.y, width: b.width, height: b.height };
        };
        const before = [...top.children].map(box);
        version.style.display = 'none';
        const hidden = [...top.children].map(box);
        version.style.display = '';
        const search = top.querySelector('.tb')!;
        const searchBefore = box(search);
        version.style.display = 'none';
        const searchHidden = box(search);
        version.style.display = '';
        return { before, hidden, searchBefore, searchHidden, nameIndex: 0 };
      });
      const extra = moved.before[0]!.width - moved.hidden[0]!.width;
      expect(extra).toBeGreaterThan(50);
      expect(moved.before[0]!.x).toBe(moved.hidden[0]!.x);
      expect(moved.before[0]!.y).toBe(moved.hidden[0]!.y);
      expect(moved.before[0]!.height).toBe(moved.hidden[0]!.height);
      expect(moved.searchBefore.x - moved.searchHidden.x).toBeCloseTo(extra, 1);
      for (let i = 3; i < moved.before.length; i += 1) {
        expect(moved.before[i]).toEqual(moved.hidden[i]);
      }
      const grow = moved.before[2]!;
      expect(grow.x - moved.hidden[2]!.x).toBeCloseTo(extra, 1);
      expect(moved.hidden[2]!.width - grow.width).toBeCloseTo(extra, 1);
    }
  }
});

test('the version has readable contrast in light and dark, shown and hidden', async ({ page }) => {
  for (const colorScheme of ['light', 'dark'] as const) {
    await page.emulateMedia({ colorScheme });
    for (const [width, height] of SIZES) {
      await page.setViewportSize({ width, height });
      await openApp(page, { shelves: SHELF_COUNTS, inbox: [{ id: 1, key: 'warranty' }], textSize: 100 });
      const number = page.locator('.about-name-version');
      if (width >= 1200) {
        await expect(number).toBeVisible();
        expect(await versionContrast(page)).toBeGreaterThanOrEqual(4.5);
      } else {
        await expect(number).toBeHidden();
      }
      expect(await auditPage(page)).toEqual([]);
    }
  }
});
