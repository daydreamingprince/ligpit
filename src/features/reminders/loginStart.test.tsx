import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { emit } from '@tauri-apps/api/event';
import { describe, expect, it } from 'vitest';
import App from '../../App';
import { installFakeCore, type FakeCore, type Scenario } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import type { FakeReminders } from './fake';

const REFUSED = "Your computer didn't allow that change.";
const APPROVAL = 'Ligpit is turned off in System Settings. Turn it on under General → Login Items.';
const HIDDEN_LINE = 'Ligpit starts hidden, so notices can reach you.';

function start(scenario: Scenario = {}): FakeCore {
  const core = installFakeCore({ inbox: [fake(1, 'warranty')], ...scenario });
  render(<App />);
  return core;
}

async function openSheet() {
  fireEvent.click(await screen.findByRole('button', { name: 'Coming Up' }));
  await screen.findByRole('heading', { name: 'Coming Up' });
  fireEvent.click(screen.getByRole('button', { name: 'When to tell you' }));
  await screen.findByRole('heading', { name: 'When to tell you' });
}

const loginSwitch = () => screen.getByRole('switch', { name: 'Start when I log in' });
const noticesSwitch = () => screen.getByRole('switch', { name: 'Show notices on this computer' });

describe('start when I log in', () => {
  it('starts the login switch off directly under the notices switch with plain words', async () => {
    const core = start({ reminders: {} });
    await openSheet();
    const switches = await screen.findAllByRole('switch');
    expect(switches.map((el) => el.textContent)).toEqual([
      'Show notices on this computer',
      'Start when I log in',
    ]);
    expect(loginSwitch()).toHaveAttribute('aria-checked', 'false');
    expect(screen.getByText(HIDDEN_LINE)).toBeTruthy();
    expect(core.called('login_start_get')).toHaveLength(1);
    expect(core.called('set_reminder_notices')).toHaveLength(0);
  });

  it('reads the live system state every time the panel opens', async () => {
    const reminders: FakeReminders = {};
    const core = start({ reminders });
    await openSheet();
    expect(await screen.findByRole('switch', { name: 'Start when I log in' })).toHaveAttribute('aria-checked', 'false');
    expect(core.called('login_start_get')).toHaveLength(1);

    fireEvent.keyDown(screen.getByRole('heading', { name: 'When to tell you' }), { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('heading', { name: 'When to tell you' })).toBeNull());
    reminders.loginStart = true;
    fireEvent.click(screen.getByRole('button', { name: 'When to tell you' }));
    await waitFor(() => expect(loginSwitch()).toHaveAttribute('aria-checked', 'true'));
    expect(core.called('login_start_get')).toHaveLength(2);
  });

  it('turns the per-user system entry on and off and shows its answer', async () => {
    const core = start({ reminders: {} });
    await openSheet();
    fireEvent.click(loginSwitch());
    await waitFor(() => expect(loginSwitch()).toHaveAttribute('aria-checked', 'true'));
    expect(core.called('login_start_set')).toEqual([{ enabled: true }]);
    expect(noticesSwitch()).toHaveAttribute('aria-checked', 'false');

    fireEvent.click(loginSwitch());
    await waitFor(() => expect(loginSwitch()).toHaveAttribute('aria-checked', 'false'));
    expect(core.called('login_start_set')).toEqual([{ enabled: true }, { enabled: false }]);
  });

  it('shows the real state when the computer refuses the change', async () => {
    const reminders: FakeReminders = {};
    const core = start({ reminders, failures: { login_start_set: 'loginStartRefused' } });
    await openSheet();
    await screen.findByText(HIDDEN_LINE);
    reminders.loginStart = true;
    fireEvent.click(loginSwitch());
    expect(await screen.findByText(REFUSED)).toBeTruthy();
    await waitFor(() => expect(loginSwitch()).toHaveAttribute('aria-checked', 'true'));
    expect(core.called('login_start_get')).toHaveLength(2);

    core.fail('login_start_set', null);
    fireEvent.click(loginSwitch());
    await waitFor(() => expect(loginSwitch()).toHaveAttribute('aria-checked', 'false'));
    expect(screen.queryByText(REFUSED)).toBeNull();
  });

  it('says Ligpit must be in Applications first and leaves the switch off', async () => {
    const core = start({ reminders: {}, failures: { login_start_set: 'notInApplications' } });
    await openSheet();
    await screen.findByText(HIDDEN_LINE);
    fireEvent.click(loginSwitch());
    expect(await screen.findByText('Ligpit must be in Applications first.')).toBeTruthy();
    expect(loginSwitch()).toHaveAttribute('aria-checked', 'false');
    expect(core.called('login_start_get')).toHaveLength(2);
  });

  it('says where to allow it in System Settings when it was turned off there', async () => {
    const core = start({ reminders: {}, failures: { login_start_set: 'loginStartNeedsApproval' } });
    await openSheet();
    await screen.findByText(HIDDEN_LINE);
    fireEvent.click(loginSwitch());
    expect(await screen.findByText(APPROVAL)).toBeTruthy();
    expect(loginSwitch()).toHaveAttribute('aria-checked', 'false');
    expect(core.called('login_start_get')).toHaveLength(2);
  });

  it('keeps the window from drawing while hidden and restores it when shown', async () => {
    const core = installFakeCore({
      inbox: [fake(1, 'warranty')],
      reminders: {},
      windowVisible: false,
    });
    render(<App />);
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBe('true'));
    expect(core.called('window_visibility_get')).toHaveLength(1);
    await emit('window-visibility', true);
    await waitFor(() => expect(document.documentElement.dataset.windowHidden).toBeUndefined());
  });
});
