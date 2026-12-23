// Development only: made-up dates for the Coming Up screens.
import { createElement } from 'react';
import { createRoot } from 'react-dom/client';
import type { Scene } from '../../dev/scenes';
import { listShelf } from '../../lib/ipc';
import { addDays, todayIso } from './dates';
import { ReminderEditor } from './ReminderEditor';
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
const list = async () => press(/^Coming Up$/);

/** Puts the editor under the sentence of the first bill, where the drawer view will have it. */
async function editor(withDate: boolean) {
  for (let i = 0; i < 30 && !document.querySelector('.drawer[data-shelf="Bills"]'); i += 1) await wait(100);
  document.querySelector<HTMLElement>('.drawer[data-shelf="Bills"]')?.click();
  for (let i = 0; i < 30 && !document.querySelector('.filed-scroll'); i += 1) await wait(100);
  // The drawer shows its own editor for a paper with a reminder; never put a second one beside it.
  await wait(400);
  if (document.querySelector('.reminder')) return;
  const [file] = await listShelf('Bills');
  const host = document.querySelector('.filed-scroll')?.appendChild(document.createElement('div'));
  if (!file || !host) return;
  createRoot(host).render(
    createElement(ReminderEditor, {
      file: withDate ? { ...file, dueDate: addDays(todayIso(), 9), reminderNote: 'Pay at the counter on Quay Lane' } : file,
    }),
  );
}

export function reminderScenes(base: Scene['scenario']): Record<string, Scene> {
  const scene = (title: string, reminders: FakeReminders, after?: Scene['after'], empty?: boolean): Scene => ({
    title, scenario: { ...(empty ? { shelves: base.shelves } : base), reminders }, after,
  });
  return {
    'due-editor': scene('Reminder on a filed paper', { items: FEW }, () => editor(true)),
    'due-editor-add': scene('Reminder on a filed paper, none yet', {}, () => editor(false)),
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
