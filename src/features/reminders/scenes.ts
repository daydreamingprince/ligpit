// Development only: made-up dates for the Coming Up screens.
import type { Scene } from '../../dev/scenes';
import type { FakeReminder, FakeReminders } from './fake';

const FEW: FakeReminder[] = [
  { title: 'Northlight power bill', shelf: 'Bills', in: -4, note: 'Pay at the counter on Quay Lane' },
  { title: 'Meridian water bill', shelf: 'Bills', in: 0 },
  { title: 'Juniper Home kettle warranty', shelf: 'Warranties', in: 4 },
  { title: 'Port Ellery library card', shelf: 'IDs', in: 4 },
  { title: 'Juniper Street prescription', shelf: 'Medical', in: 18 },
  { title: 'Ashgrove tenancy letter', shelf: 'Important', in: 75 },
  { title: 'Harbourside hedge trimmer warranty', shelf: 'Warranties', in: 436 },
];
const SHELF = ['Bills', 'Warranties', 'IDs', 'Medical', 'Important', 'Receipts'] as const;
const SIXTY: FakeReminder[] = Array.from({ length: 60 }, (_, i) => ({
  title: `${['Northlight', 'Meridian', 'Juniper Home', 'Cobble Cycles', 'Quay Hardware'][i % 5]} ${['bill', 'warranty', 'card', 'note', 'letter'][i % 5]} ${i + 1}`,
  shelf: SHELF[i % 6]!,
  in: Math.floor(i / 3) * 4 - 12,
}));

const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));
async function press(label: RegExp) {
  for (let i = 0; i < 30; i += 1) {
    const found = [...document.querySelectorAll<HTMLElement>('button')].find((b) => label.test(b.getAttribute('aria-label') ?? b.textContent ?? ''));
    if (found) return found.click();
    await wait(100);
  }
}
const list = async () => { await wait(100); document.querySelector<HTMLElement>('[data-place="coming"]')?.click(); };

export function reminderScenes(base: Scene['scenario']): Record<string, Scene> {
  const scene = (title: string, reminders: FakeReminders, after?: Scene['after'], empty?: boolean): Scene => ({
    title, scenario: { ...(empty ? { shelves: base.shelves } : base), reminders }, after,
  });
  return {
    'due-desk': scene('Something is due', { items: FEW }),
    'due-empty-desk': scene('Something is due, clear desk', { items: FEW }, undefined, true),
    'due-list': scene('Coming Up', { items: FEW }, list),
    'due-later': scene('Coming Up, remind me later', { items: FEW }, async () => { await list(); await press(/^Remind me later/); }),
    'due-times': scene('Coming Up, when to tell you', { items: FEW }, async () => { await list(); await press(/^When to tell you$/); }),
    'due-blocked': scene('Coming Up, the system says no', { items: FEW, answer: 'denied' }, async () => {
      await list();
      await press(/^When to tell you$/);
      await wait(300);
      document.querySelector<HTMLElement>('[role="switch"]')?.click();
    }),
    'due-paid': scene('Coming Up, marked paid', { items: FEW }, async () => { await list(); await press(/^Paid: /); }),
    'due-sixty': scene('Coming Up, 60 things', { items: SIXTY }, list),
    'due-none': scene('Coming Up, nothing due', {}, list),
  };
}
