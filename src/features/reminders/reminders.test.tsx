import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../../App';
import { installFakeCore, type FakeCore, type Scenario } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import { group } from './ComingUp';
import { ReminderEditor } from './ReminderEditor';
import { addDays, dueWords, todayIso } from './dates';
import { PROPOSED_TIMES, type FakeReminder } from './fake';
import type { ReminderRow } from './ipc';
import { leadWords } from './ReminderTimes';

const row = (over: Partial<ReminderRow>): ReminderRow => ({
  sha256: 'a', path: 'Bills/a.pdf', title: 'A bill', shelf: 'Bills', dueDate: '2026-12-23', state: 'pending', note: null, ...over,
});

const ITEMS: FakeReminder[] = [
  { title: 'Northlight power bill', shelf: 'Bills', in: -4 },
  { title: 'Juniper Home kettle warranty', shelf: 'Warranties', in: 4 },
  { title: 'Ashgrove tenancy letter', shelf: 'Important', in: 400 },
];

function start(scenario: Scenario = {}): FakeCore {
  const core = installFakeCore({ inbox: [fake(1, 'warranty')], ...scenario });
  render(<App />);
  return core;
}
// Two papers in every drawer, so each line has a real paper to open.
const DRAWERS: Scenario['shelves'] = [[2, null], [2, null], [2, null], [2, null], [2, null], [2, null]];
const openList = async () => {
  fireEvent.click(await screen.findByRole('button', { name: 'Coming Up' }));
  await screen.findByRole('heading', { name: 'Coming Up' });
};
const card = () => screen.queryByRole('button', { name: /Open the list/ });

afterEach(() => vi.useRealTimers());

describe('dates', () => {
  it('splits overdue, this week and later, keeping one day together', () => {
    const groups = group(
      [
        row({ sha256: '1', dueDate: '2026-12-22' }),
        row({ sha256: '2', dueDate: '2026-12-29' }),
        row({ sha256: '3', dueDate: '2026-12-30' }),
        row({ sha256: '4', dueDate: '2026-12-29' }),
      ],
      '2026-12-23',
    );
    expect(groups.map((g) => [g.title, g.count])).toEqual([['Overdue', 1], ['This week', 2], ['Later', 1]]);
    expect(groups[1]!.days).toHaveLength(1);
  });

  it('says when something is due, with the year only for another year', () => {
    expect(dueWords('2026-12-19', '2026-12-23')).toBe('Was due 19 Dec');
    expect(dueWords('2026-12-23', '2026-12-23')).toBe('Due today');
    expect(dueWords('2026-12-24', '2026-12-23')).toBe('Due tomorrow');
    expect(dueWords('2028-03-04', '2026-12-23')).toBe('Due 4 Mar 2028');
    expect(dueWords('2026-12-27', '2026-12-23', 'Warranties')).toBe('Cover ends in 4 days');
    expect(dueWords('2026-12-27', '2026-12-23', 'IDs')).toBe('Expires in 4 days');
    expect(dueWords('2026-12-19', '2026-12-23', 'Warranties')).toBe('Cover ended 19 Dec');
    expect(dueWords('2026-12-19', '2026-12-23', 'IDs')).toBe('Expired 19 Dec');
  });

  it('words the proposed times', () => {
    expect(leadWords(PROPOSED_TIMES.bills)).toBe('3 days before and on the day');
    expect(leadWords(PROPOSED_TIMES.passports)).toBe('6 months before');
    expect(leadWords(PROPOSED_TIMES.medical)).toBe('1 week before');
  });
});

describe('on the desk', () => {
  it('has no calendar when nothing is due, and the list still opens', async () => {
    start({ reminders: { items: [{ title: 'Far off', shelf: 'IDs', in: 200 }] } });
    await screen.findByRole('button', { name: /File it/ });
    expect(card()).toBeNull();
    await openList();
    expect(await screen.findByText('Far off')).toBeTruthy();
  });

  it('shows the most urgent paper and how many more', async () => {
    start({ reminders: { items: ITEMS } });
    const button = await screen.findByRole('button', { name: /Open the list/ });
    expect(button.textContent).toContain('Northlight power bill');
    expect(button.textContent).toContain('1 more');
  });

  it('says so when nothing has a date', async () => {
    start();
    await openList();
    expect(await screen.findByText('Nothing to remind you about.')).toBeTruthy();
  });
});

describe('the list', () => {
  it('says in its header how many are overdue', async () => {
    start({ reminders: { items: ITEMS } });
    await openList();
    await screen.findByText('Ashgrove tenancy letter');
    expect(document.querySelector('.coming-count')!.textContent).toBe('3 dates · 1 overdue');
  });

  it('marks a bill paid and puts it back with Undo, leaving filings alone', async () => {
    const core = start({ reminders: { items: ITEMS } });
    await openList();
    fireEvent.click(await screen.findByRole('button', { name: 'Paid: Northlight power bill' }));
    await waitFor(() => expect(screen.queryByText('Northlight power bill')).toBeNull());
    expect(screen.getByText('Marked paid.')).toBeTruthy();
    fireEvent.keyDown(window, { key: 'z', metaKey: true });
    expect(await screen.findByText('Northlight power bill')).toBeTruthy();
    expect(core.called('undo_done')).toHaveLength(1);
    expect(core.called('undo_filing')).toHaveLength(0);
  });

  it('puts one off to another day, with Undo', async () => {
    const core = start({ reminders: { items: ITEMS } });
    await openList();
    fireEvent.click(await screen.findByRole('button', { name: 'Remind me later: Juniper Home kettle warranty' }));
    fireEvent.click(screen.getByRole('button', { name: /In 3 days/ }));
    await waitFor(() => expect(screen.queryByText('Juniper Home kettle warranty')).toBeNull());
    expect(core.called('snooze_reminder')[0]!.until).toBe(addDays(todayIso(), 3));
    fireEvent.click(screen.getByRole('button', { name: /Undo/ }));
    expect(await screen.findByText('Juniper Home kettle warranty')).toBeTruthy();
  });

  it('moves a paper when its date is corrected', async () => {
    const core = start({ reminders: { items: ITEMS } });
    await openList();
    fireEvent.click(await screen.findByRole('button', { name: 'Change the date: Northlight power bill' }));
    fireEvent.change(screen.getByLabelText('Right date'), { target: { value: addDays(todayIso(), 2) } });
    fireEvent.click(screen.getByRole('button', { name: 'Save date' }));
    await waitFor(() => expect(screen.queryByRole('region', { name: 'Overdue' })).toBeNull());
    expect(within(screen.getByRole('region', { name: 'This week' })).getByText('Northlight power bill')).toBeTruthy();
    expect(core.called('set_reminder')).toHaveLength(1);
  });

  it('keeps the line and says so when saving fails', async () => {
    start({ reminders: { items: ITEMS }, failures: { done_reminder: 'metadataFailed' } });
    await openList();
    fireEvent.click(await screen.findByRole('button', { name: 'Paid: Northlight power bill' }));
    expect(await screen.findByText(/couldn’t be saved/)).toBeTruthy();
    expect(screen.getByText('Northlight power bill')).toBeTruthy();
  });

  it('opens the paper a line belongs to', async () => {
    const core = start({ shelves: DRAWERS, reminders: { items: ITEMS } });
    await openList();
    fireEvent.click(await screen.findByRole('button', { name: /^Juniper Home kettle warranty/ }));
    expect(await screen.findByRole('dialog')).toBeTruthy();
    expect(core.called('list_shelf')).toEqual([{ shelf: 'Warranties' }]);
  });

  it('closes the sheet of times first, and the large view before the list', async () => {
    start({ shelves: DRAWERS, reminders: { items: ITEMS } });
    await openList();
    fireEvent.click(screen.getByRole('button', { name: 'When to tell you' }));
    fireEvent.keyDown(await screen.findByRole('switch', { name: 'Show notices on this computer' }), { key: 'Escape' });
    expect(screen.queryByRole('heading', { name: 'When to tell you' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /^Juniper Home kettle warranty/ }));
    const dialog = await screen.findByRole('dialog');
    fireEvent.keyDown(dialog, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(screen.getByRole('heading', { name: 'Coming Up' })).toBeTruthy();
  });

  it('holds 60 papers', async () => {
    start({ reminders: { items: Array.from({ length: 60 }, (_, i) => ({ title: `Paper ${i}`, shelf: 'Bills' as const, in: i - 10 })) } });
    await openList();
    await screen.findByText('Paper 59');
    expect(document.querySelectorAll('.due')).toHaveLength(60);
  });

  it('goes back with Escape and ignores the desk keys meanwhile', async () => {
    const core = start({ reminders: { items: ITEMS } });
    await openList();
    for (const key of ['Enter', '1', 'Escape']) fireEvent.keyDown(document.body, { key });
    expect(await screen.findByRole('button', { name: /File it/ })).toBeTruthy();
    expect(core.filed).toHaveLength(0);
  });
});

describe('the reminder on a filed paper', () => {
  const paper = fake(9, 'bill').view;
  const write = (name: string, text: string) => {
    const word = screen.getByRole('textbox', { name });
    word.focus();
    word.textContent = text;
    fireEvent.blur(word);
  };

  it('adds a date and a note, and takes each back with Undo', async () => {
    const core = installFakeCore({ shelves: DRAWERS });
    render(<ReminderEditor file={{ ...paper, shelf: 'Bills' }} />);
    fireEvent.click(screen.getByRole('button', { name: 'Add a reminder' }));
    write('Date to remember, add a date', '4 Jan 2027');
    expect(await screen.findByText('Reminder set for 4 Jan 2027.')).toBeTruthy();
    write('Note', 'Pay at the counter');
    expect(await screen.findByText('Note saved.')).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /Undo/ }));
    expect(await screen.findByText('Put back.')).toBeTruthy();
    expect(core.called('set_reminder').at(-1)).toMatchObject({ dueDate: '2027-01-04', note: null });
  });

  it('removes a reminder and puts it back', async () => {
    const core = installFakeCore({ shelves: DRAWERS });
    render(<ReminderEditor file={{ ...paper, shelf: 'Bills', dueDate: '2027-01-04', reminderNote: 'Cash' }} />);
    fireEvent.click(screen.getByRole('button', { name: 'Remove reminder' }));
    expect(await screen.findByText('Reminder removed.')).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Add a reminder' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: /Undo/ }));
    expect(await screen.findByText('Put back.')).toBeTruthy();
    expect(core.called('set_reminder')).toEqual([{ sha256: paper.sha256, dueDate: '2027-01-04', note: 'Cash' }]);
  });

  it.each([
    ['done', { state: 'done' }, 'done_reminder', {}],
    ['snoozed', { state: 'snoozed', snoozedUntil: '2027-01-02' }, 'snooze_reminder', { until: '2027-01-02' }],
  ])('keeps a %s reminder that way when its removal is undone', async (_, was, command, sent) => {
    const core = installFakeCore({ shelves: DRAWERS });
    render(<ReminderEditor file={{ ...paper, shelf: 'Bills', dueDate: '2027-01-04', ...was }} />);
    fireEvent.click(screen.getByRole('button', { name: 'Remove reminder' }));
    await screen.findByText('Reminder removed.');
    fireEvent.click(screen.getByRole('button', { name: /Undo/ }));
    await waitFor(() => expect(core.called(command)).toEqual([{ sha256: paper.sha256, ...sent }]));
  });

  it('refuses a date it cannot read and saves nothing', async () => {
    const core = installFakeCore({ shelves: DRAWERS });
    render(<ReminderEditor file={{ ...paper, shelf: 'IDs', dueDate: '2027-01-04' }} />);
    write('Date to remember', '1/2/27');
    expect(await screen.findByText(/date/i, { selector: '.reminder-said' })).toBeTruthy();
    expect(core.called('set_reminder')).toHaveLength(0);
  });
});

describe('notices', () => {
  const sheet = async () => {
    await openList();
    fireEvent.click(screen.getByRole('button', { name: 'When to tell you' }));
    return screen.findByRole('switch', { name: 'Show notices on this computer' });
  };

  it('asks the system only after notices are turned on', async () => {
    const core = start({ reminders: {} });
    const toggle = await sheet();
    expect(core.called('request_notification_permission')).toHaveLength(0);
    fireEvent.click(toggle);
    expect(await screen.findByText('On. Notices appear only while Ligpit is running.')).toBeTruthy();
    expect(core.called('request_notification_permission')).toHaveLength(1);
  });

  it('says plainly when the system says no', async () => {
    start({ reminders: { answer: 'denied' } });
    fireEvent.click(await sheet());
    expect(await screen.findByText(/notifications are off for Ligpit/)).toBeTruthy();
  });

  it('saves the time for one kind of paper', async () => {
    const core = start({ reminders: {} });
    await sheet();
    fireEvent.change(screen.getByLabelText('Warranties'), { target: { value: JSON.stringify([{ days: 7 }]) } });
    expect(core.called('set_reminder_times')[0]).toEqual({ kind: 'warranties', before: [{ days: 7 }] });
  });
});

it('keeps the keyboard on the row trigger when putting off or changing the date fails', async () => {
  const core = start({ reminders: { items: ITEMS }, failures: { snooze_reminder: 'metadataFailed', set_reminder: 'metadataFailed' } });
  await openList();
  const later = await screen.findByRole('button', { name: 'Remind me later: Juniper Home kettle warranty' });
  fireEvent.click(later);
  const option = await screen.findByRole('button', { name: /In 3 days/ });
  option.focus();
  fireEvent.click(option);
  await waitFor(() => expect(core.called('snooze_reminder')).toHaveLength(1));
  await waitFor(() => expect(screen.getByText(/couldn’t be saved/)).toBeTruthy());
  expect(later).toHaveFocus();

  const change = screen.getByRole('button', { name: 'Change the date: Northlight power bill' });
  fireEvent.click(change);
  fireEvent.change(screen.getByLabelText('Right date'), { target: { value: addDays(todayIso(), 2) } });
  const save = screen.getByRole('button', { name: 'Save date' });
  save.focus();
  fireEvent.click(save);
  await waitFor(() => expect(core.called('set_reminder')).toHaveLength(1));
  await waitFor(() => expect(change).toHaveFocus());
});

it('gives the empty list a region name and takes the keyboard there', async () => {
  start();
  await openList();
  await screen.findByText('Nothing to remind you about.');
  expect(screen.getByRole('region', { name: 'Coming Up' })).toHaveFocus();
});

it('leaves the reminder time menu native: on a Mac an arrow key only opens the list', async () => {
  const core = start({ reminders: {} });
  await openList();
  fireEvent.click(screen.getByRole('button', { name: 'When to tell you' }));
  await screen.findByRole('switch', { name: 'Show notices on this computer' });
  const select = screen.getByLabelText('Warranties') as HTMLSelectElement;
  const before = select.value;
  select.focus();
  const arrow = new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true });
  select.dispatchEvent(arrow);
  expect(arrow.defaultPrevented).toBe(false);
  expect(select.value).toBe(before);
  expect(core.called('set_reminder_times')).toHaveLength(0);
  expect(select).toHaveFocus();
  // The system commits a choice with its own change event; that is what saves it.
  fireEvent.change(select, { target: { value: JSON.stringify([{ days: 90 }]) } });
  await waitFor(() => expect(core.called('set_reminder_times')[0]).toEqual({ kind: 'warranties', before: [{ days: 90 }] }));
  await waitFor(() => expect(select.value).not.toBe(before));
});

it('keeps focus on a control that is still there when a reminder is put off or its date saved', async () => {
  const core = start({ reminders: { items: ITEMS } });
  await openList();
  const later = await screen.findByRole('button', { name: 'Remind me later: Juniper Home kettle warranty' });
  fireEvent.click(later);
  await screen.findByRole('button', { name: /In 3 days/ });
  const times = screen.getByRole('button', { name: 'When to tell you' });
  times.focus();
  fireEvent.click(screen.getByRole('button', { name: /In 3 days/ }));
  await waitFor(() => expect(core.called('snooze_reminder')).toHaveLength(1));
  await waitFor(() => expect(screen.queryByRole('group', { name: 'Remind me again' })).toBeNull());
  expect(times).toHaveFocus();

  const change = screen.getByRole('button', { name: 'Change the date: Northlight power bill' });
  fireEvent.click(change);
  fireEvent.change(screen.getByLabelText('Right date'), { target: { value: addDays(todayIso(), 2) } });
  times.focus();
  fireEvent.click(screen.getByRole('button', { name: 'Save date' }));
  await waitFor(() => expect(core.called('set_reminder')).toHaveLength(1));
  await waitFor(() => expect(screen.queryByLabelText('Right date')).toBeNull());
  expect(times).toHaveFocus();
});
