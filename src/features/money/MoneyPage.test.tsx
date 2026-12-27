import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { installFakeCore } from '../../dev/fakeCore';
import { moneyDemo } from '../../dev/moneyDemo';
import * as ipc from '../../lib/ipc';
import type { MoneyData } from '../../lib/ipc';
import { MoneyPage } from './MoneyPage';

afterEach(() => {
  cleanup();
  clearMocks();
});

const open = async (money = moneyDemo(), onLook = vi.fn(), onBack = vi.fn()) => {
  const core = installFakeCore({ money });
  render(<MoneyPage onLook={onLook} onBack={onBack} />);
  await screen.findByRole('article', { name: /December 2026/ });
  // The page listens for keys just after it draws, so let that happen before a test presses one.
  await act(async () => {});
  return { core, onLook, onBack };
};
const press = (key: string) => fireEvent.keyDown(window, { key });

it('brings out the paper behind a line, and Escape puts it back before leaving', async () => {
  const { onBack, onLook } = await open();
  fireEvent.click(screen.getByRole('button', { name: /^Kopi Alon, ₱?285\.00/ }));
  fireEvent.click(await screen.findByRole('button', { name: /Look closer at Kopi Alon/ }));
  expect(onLook).toHaveBeenCalledWith(expect.any(Number));
  press('Escape');
  expect(screen.queryByRole('button', { name: /Look closer/ })).toBeNull();
  expect(onBack).not.toHaveBeenCalled();
  press('Escape');
  expect(onBack).toHaveBeenCalled();
});

it('asks for a missing currency, counts the answer, and takes it back', async () => {
  const { core } = await open();
  fireEvent.click(screen.getByRole('button', { name: 'Philippine Peso' }));
  fireEvent.click(await screen.findByRole('button', { name: 'Undo PHP for Corner Hardware Uno' }));
  expect(core.called('money_set_currency').map((a) => a.currency)).toEqual(['PHP', null]);
  expect(await screen.findByRole('heading', { name: 'Which currency?' })).toBeTruthy();
});

it('takes back the answer before with the keyboard, after one was undone on the receipt', async () => {
  const { core } = await open();
  fireEvent.click(screen.getByRole('button', { name: 'Philippine Peso' }));
  fireEvent.click(screen.getByRole('button', { name: 'Yes, count it once' }));
  fireEvent.click(await screen.findByRole('button', { name: /^Undo the answer about/ }));
  fireEvent.keyDown(window, { key: 'z', metaKey: true });
  expect(core.called('money_set_currency').map((a) => a.currency)).toEqual(['PHP', null]);
});

it('waits for an answer about a possible double', async () => {
  const { core } = await open();
  expect(screen.getByRole('button', { name: /includes a possible double, ₱11,780\.15/ })).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Yes, count it once' }));
  expect(await screen.findByRole('button', { name: /^Total in Philippine Peso, ₱8,100\.15/ })).toBeTruthy();
  expect(core.called('money_decide_double')[0]!.decision).toBe('same');
});

it('changes month, hides amounts and shows the year', async () => {
  await open();
  press('ArrowRight');
  expect(screen.getByText('No papers dated January 2027.')).toBeTruthy();
  press('ArrowLeft');
  press('h');
  expect(document.body.textContent).not.toContain('₱11,780.15');
  press('h');
  press('y');
  expect(screen.getByRole('button', { name: /^December, ₱11,780\.15/ })).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: 'Show as table' }));
  expect(screen.getByRole('table')).toBeTruthy();
});

it('opens on where the money went, one total for each currency and never one sum', async () => {
  await open();
  const went = within(screen.getByRole('group', { name: 'Where it went' }));
  for (const name of ['Philippine Peso', 'US Dollar', 'Euro']) expect(went.getByText(name)).toBeTruthy();
  expect(went.getAllByText(/^(Most|All) on /)).toHaveLength(3);
});

it('asks about three papers with no currency at a time, and says how many wait', async () => {
  await open(moneyDemo(Array.from({ length: 5 }, (_, i) => ['2026-12-05', `Stall ${i + 1}`, 'Food', '1000', { currency: null }])));
  expect(screen.getAllByRole('heading', { name: 'Which currency?' })).toHaveLength(3);
  expect(screen.getByText('2 more after these.')).toBeTruthy();
});

it('says what to do when nothing is filed', async () => {
  await open(moneyDemo([]));
  expect(screen.getByText(/Drop a receipt or bill/)).toBeTruthy();
});

it('keeps focus in the page on a control after answers, take-back, month, year and direction changes', async () => {
  const { core } = await open();
  await waitFor(() => expect(document.activeElement).toHaveClass('rc-line'));

  fireEvent.keyDown(window, { key: 'ArrowRight' });
  await waitFor(() => expect(document.activeElement).toMatchObject({ tagName: 'BUTTON' }));
  expect(document.activeElement).not.toBe(document.body);
  fireEvent.keyDown(window, { key: 'ArrowLeft' });
  await waitFor(() => expect(document.activeElement).toHaveClass('rc-line'));

  fireEvent.keyDown(window, { key: 'y' });
  await waitFor(() => expect(document.activeElement?.closest('.year-strips')).not.toBeNull());
  expect(document.activeElement?.tagName).toBe('BUTTON');
  fireEvent.keyDown(window, { key: 'y' });
  await waitFor(() => expect(document.activeElement).toHaveClass('rc-line'));

  fireEvent.keyDown(window, { key: 'i' });
  await waitFor(() => expect(document.activeElement).toHaveClass('rc-line'));
  fireEvent.keyDown(window, { key: 'i' });
  await waitFor(() => expect(document.activeElement).toHaveClass('rc-line'));

  fireEvent.click(screen.getByRole('button', { name: 'Philippine Peso' }));
  await waitFor(() => expect(core.called('money_set_currency')).toHaveLength(1));
  await waitFor(() => {
    expect(document.activeElement).not.toBe(document.body);
    expect(document.activeElement).not.toHaveClass('money');
  });

  fireEvent.keyDown(window, { key: 'z', ctrlKey: true });
  await waitFor(() => expect(core.called('money_set_currency')).toHaveLength(2));
  await waitFor(() => {
    expect(document.activeElement).not.toBe(document.body);
    expect(document.activeElement).not.toHaveClass('money');
  });

  fireEvent.click(screen.getByRole('button', { name: 'Yes, count it once' }));
  await waitFor(() => expect(core.called('money_decide_double')).toHaveLength(1));
  await waitFor(() => {
    expect(document.activeElement).not.toBe(document.body);
    expect(document.activeElement).not.toHaveClass('money');
  });
});

it('keeps focus in Other currency when a slow answer finishes', async () => {
  const { core } = await open(moneyDemo([
    ['2026-12-05', 'Corner Hardware Uno', 'Home', '125000', { currency: null }],
    ['2026-12-06', 'Sari Mart Luntian', 'Groceries', '247350', { currency: null }],
  ]));
  const cards = screen.getAllByRole('article').filter((el) => el.classList.contains('ask'));
  expect(cards).toHaveLength(2);
  const release = core.hold('money_set_currency');
  const save = within(cards[0]!).getByRole('button', { name: 'Philippine Peso' });
  save.focus();
  fireEvent.click(save);
  await waitFor(() => expect(core.called('money_set_currency')).toHaveLength(1));
  const other = within(cards[1]!).getByRole('textbox', { name: 'Other currency, three letters' });
  other.focus();
  fireEvent.change(other, { target: { value: 'us' } });
  await act(async () => release());
  await waitFor(() => expect(screen.getAllByRole('article').filter((el) => el.classList.contains('ask'))).toHaveLength(1));
  expect(other).toHaveFocus();
  expect(other).toHaveValue('us');
});

it('puts focus on the next question itself, named by its question, after an answer', async () => {
  const { core } = await open();
  const save = screen.getByRole('button', { name: 'Philippine Peso' });
  save.focus();
  fireEvent.click(save);
  await waitFor(() => expect(core.called('money_set_currency')).toHaveLength(1));
  await waitFor(() => expect(screen.getByRole('article', { name: 'Is this one payment?' })).toHaveFocus());
});

it('answers only one question when Enter is pressed twice quickly', async () => {
  const { core } = await open();
  const release = core.hold('money_set_currency');
  const save = screen.getByRole('button', { name: 'Philippine Peso' });
  save.focus();
  fireEvent.click(save);
  fireEvent.click(save);
  await waitFor(() => expect(core.called('money_set_currency')).toHaveLength(1));
  await act(async () => release());
  await waitFor(() => expect(screen.getAllByRole('article').filter((el) => el.classList.contains('ask'))).toHaveLength(1));
  const next = screen.getByRole('article', { name: 'Is this one payment?' });
  expect(next).toHaveFocus();
  await act(async () => {
    fireEvent.click(next);
  });
  expect(core.called('money_set_currency')).toHaveLength(1);
  expect(core.called('money_decide_double')).toHaveLength(0);
});

it('keeps focus on a button that is still there through month, year and direction keys', async () => {
  await open();
  const before = screen.getByRole('button', { name: 'Month before' });
  before.focus();
  press('ArrowLeft');
  await waitFor(() => expect(before).toHaveFocus());
  const year = screen.getByRole('button', { name: 'Year' });
  year.focus();
  press('y');
  await waitFor(() => expect(year).toHaveFocus());
  const moneyIn = screen.getByRole('button', { name: 'Money in' });
  moneyIn.focus();
  press('i');
  await waitFor(() => expect(moneyIn).toHaveFocus());
});

it('does not say a paper counts when the answer could not be saved', async () => {
  const { core } = await open();
  core.fail('money_set_currency', 'moneyFailed');
  fireEvent.click(screen.getByRole('button', { name: 'Philippine Peso' }));
  expect(await screen.findByRole('alert')).toHaveTextContent('That answer couldn’t be saved. Try again.');
  await act(async () => {});
  expect(screen.queryByText(/counted in PHP/)).toBeNull();
  expect(document.querySelector('.slip.on')).toBeNull();
});

it('keeps the newest amounts when an older reading of them arrives late', async () => {
  const { data: before } = moneyDemo([['2026-12-05', 'Corner Hardware Uno', 'Home', '125000']]);
  installFakeCore();
  const answers: ((data: MoneyData) => void)[] = [];
  const spy = vi.spyOn(ipc, 'moneyList').mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
  const page = render(<MoneyPage onLook={() => {}} onBack={() => {}} revision={1} />);
  page.rerender(<MoneyPage onLook={() => {}} onBack={() => {}} revision={2} />);
  const { data: after } = moneyDemo([['2026-12-05', 'Corner Hardware Uno', 'Home', '999900']]);
  await act(async () => answers.at(-1)!(after));
  await act(async () => answers.slice(0, -1).forEach((resolve) => resolve(before)));
  expect(screen.getByRole('button', { name: /^Total in Philippine Peso, ₱9,999\.00/ })).toBeTruthy();
  spy.mockRestore();
});
