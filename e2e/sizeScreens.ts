// Every screen of the app, one at a time, for the text size visits.
import { expect, type Page } from '@playwright/test';
import { devDrag, openApp, pressKey, SHELF_COUNTS, type Setup } from './support';

const KEYS = ['warranty', 'receipt', 'bill', 'medical', 'idcard', 'long', 'locked', 'unreadable', 'noText', 'unsupported', 'doubtful', 'unknown'];
export const papers = (count: number) => Array.from({ length: count }, (_, i) => ({ id: i + 1, key: KEYS[i % KEYS.length]! }));

export interface Screen {
  name: string;
  setup: Setup;
  show: (page: Page) => Promise<void>;
}

const desk = (name: string, inbox: Setup['inbox'], show: Screen['show'] = async () => {}): Screen => ({
  name,
  setup: { shelves: SHELF_COUNTS, inbox },
  show: async (page) => {
    if (inbox?.length) {
      await expect(page.locator('.sheet .page, .sheet .page-caption').first()).toBeVisible();
    } else {
      await expect(page.locator('.clear h1')).toBeVisible();
    }
    await show(page);
  },
});

const about = async (page: Page) => {
  await page.getByRole('button', { name: 'About Ligpit' }).click();
  await expect(page.getByRole('dialog', { name: 'Ligpit' })).toBeVisible();
};

const drawer = async (page: Page) => {
  await page.locator('[data-shelf="Warranties"]').click();
  await expect(page.getByRole('listbox', { name: 'Papers in Warranties' }).getByRole('option').first()).toBeVisible();
};

const preview = async (page: Page) => {
  await page.locator('button.sheet').click();
  await expect(page.locator('.preview-turn .page')).toHaveAttribute('data-drawn', 'true');
};

export const SCREENS: Screen[] = [
  desk('desk-0', []),
  desk('desk-1', papers(1)),
  desk('desk-4', papers(4)),
  desk('desk-30', papers(30)),
  desk('desk-locked', [{ id: 1, key: 'locked' }, { id: 2, key: 'unreadable' }, { id: 3, key: 'unsupported' }]),
  desk('desk-long', [{ id: 1, key: 'long' }]),
  desk('menu', papers(4), async (page) => {
    await page.locator('.say .chip').click();
    await expect(page.getByRole('menu')).toBeVisible();
  }),
  desk('grid', papers(30), async (page) => {
    await page.getByRole('button', { name: /See all/ }).click();
    await expect(page.locator('.grid li').first()).toBeVisible();
  }),
  desk('filed', papers(4), async (page) => {
    await pressKey(page, 'Enter');
    await expect(page.locator('.slip.on')).toBeVisible();
  }),
  {
    name: 'first-run',
    setup: { status: { state: 'noVault', vault: null }, syncKind: 'GoogleDrive' },
    show: async (page) => {
      await expect(page.locator('.sheet-card')).toBeVisible();
    },
  },
  {
    name: 'missing',
    setup: { status: { state: 'missing', code: 'vaultMissing' } },
    show: async (page) => {
      await expect(page.locator('.sheet-card')).toBeVisible();
    },
  },
  desk('drawer', papers(4), drawer),
  desk('large-view', papers(4), preview),
  desk('large-text-pane', papers(4), async (page) => {
    await preview(page);
    await page.getByRole('button', { name: 'Show the text' }).click();
    await expect(page.locator('.preview-text pre')).toBeVisible();
  }),
  desk('search', papers(4), async (page) => {
    await pressKey(page, 'ControlOrMeta+k');
    await page.keyboard.type('records');
    await expect(page.getByRole('listbox', { name: 'Results' }).getByRole('option').first()).toBeVisible();
  }),
  desk('search-start', papers(4), async (page) => {
    await pressKey(page, 'ControlOrMeta+k');
    await expect(page.getByRole('dialog', { name: 'Search' })).toBeVisible();
  }),
  desk('keys', papers(4), async (page) => {
    await pressKey(page, '?');
    await expect(page.locator('.keys-card')).toBeVisible();
  }),
  desk('size-card', papers(4), async (page) => {
    await page.getByRole('button', { name: /Text size/ }).click();
    await expect(page.locator('.size-card')).toBeVisible();
  }),
  desk('about', papers(4), about),
  desk('whats-new', papers(4), async (page) => {
    await about(page);
    await page.getByRole('button', { name: 'What’s new' }).click();
    await expect(page.getByRole('dialog', { name: 'What’s new' })).toBeVisible();
  }),
  desk('drop', papers(4), async (page) => {
    await devDrag(page, 'enter', ['/made-up/a.pdf']);
    await expect(page.locator('.drop')).toBeVisible();
  }),
  {
    name: 'band',
    setup: {
      shelves: SHELF_COUNTS,
      inbox: papers(4),
      dropped: ['notes.txt', 'recording.mp3'].map((sourceName) => ({ sourceName, status: 'notAdded', path: null, duplicateOf: null, id: null, code: 'unsupportedType', message: null })),
    },
    show: async (page) => {
      await devDrag(page, 'drop', ['/made-up/notes.txt']);
      await expect(page.locator('.band')).toBeVisible();
    },
  },
];

export async function show(page: Page, screen: Screen, textSize: number) {
  await openApp(page, { ...screen.setup, textSize });
  await screen.show(page);
  // Let the entry animations end, so that what is measured is where things come to rest.
  await page.evaluate(() => Promise.all(document.getAnimations().filter((a) => a.effect!.getTiming().iterations !== Infinity).map((a) => a.finished.catch(() => {}))));
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
}
