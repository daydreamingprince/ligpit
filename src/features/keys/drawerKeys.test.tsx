import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it } from 'vitest';
import App from '../../App';
import { installFakeCore, type Scenario } from '../../dev/fakeCore';
import { many } from '../../dev/papers';

afterEach(() => {
  cleanup();
  clearMocks();
});

const press = (key: string, more: KeyboardEventInit = {}) =>
  act(async () => void fireEvent.keyDown(document.activeElement ?? window, { key, ...more }));
const heading = (name: string) => screen.queryByRole('heading', { name, level: 1 });

async function open(scenario: Scenario) {
  const core = installFakeCore(scenario);
  render(<App />);
  await screen.findByRole('group', { name: 'Drawers' });
  await act(async () => {});
  return core;
}

describe('the numbers on the drawers', () => {
  it('opens another drawer from an open one, and ignores its own and a held key', async () => {
    await open({});
    await press('1');
    expect(heading('Receipts')).toBeInTheDocument();
    await press('3', { repeat: true });
    expect(heading('Receipts')).toBeInTheDocument();
    await press('3');
    expect(heading('Bills')).toBeInTheDocument();
    await press('3');
    expect(heading('Bills')).toBeInTheDocument();
    await press('Escape');
    expect(heading('Bills')).not.toBeInTheDocument();
  });

  it('opens a drawer from See all, filing and changing nothing, and comes back to the same place', async () => {
    const core = await open({ inbox: many(12) });
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'See all 12' })));
    await press('ArrowRight');
    await press('ArrowRight');
    const place = document.activeElement!.getAttribute('aria-label');
    await press('2');
    expect(heading('Warranties')).toBeInTheDocument();
    await press('Escape');
    expect(document.activeElement).toHaveAttribute('aria-label', place);
    expect(core.filed).toEqual([]);
    expect(core.called('file_file')).toEqual([]);
    expect(core.called('move_file')).toEqual([]);
  });
});
