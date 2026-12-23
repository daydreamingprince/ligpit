import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from './App';
import { installFakeCore } from './dev/fakeCore';
import { many } from './dev/papers';
import { useLayer } from './features/look/useLayer';
// @ts-ignore: tests run in Node, the app's types do not.
import { readFileSync } from 'node:fs';

afterEach(() => {
  cleanup();
  clearMocks();
  vi.restoreAllMocks();
});

const press = (key: string) => act(async () => void fireEvent.keyDown(document.activeElement ?? window, { key }));
const rows = () => [...document.querySelectorAll<HTMLElement>('.pile-list [role="option"]')];
const at = () => rows().findIndex((row) => row.getAttribute('aria-selected') === 'true');

async function desk(count = 3) {
  const core = installFakeCore({ inbox: many(count) });
  render(<App />);
  await screen.findByRole('button', { name: /File it/ });
  return core;
}

describe('single keys', () => {
  it('do nothing on a button, and work on the paper', async () => {
    await desk();
    const drawer = () => document.querySelector('.say .chip')!.textContent;
    const before = drawer();
    screen.getByRole('button', { name: /^Add files/ }).focus();
    for (const key of ['1', '2', 'j']) await press(key);
    expect([drawer(), at()]).toEqual([before, 0]);
    screen.getByRole('button', { name: /^Look closer/ }).focus();
    await press('j');
    expect(at()).toBe(1);
  });

  it('open the next drawer from an empty one', async () => {
    await desk();
    const drawers = document.querySelectorAll<HTMLElement>('.cabinet button');
    await act(async () => drawers[2]!.click());
    expect(await screen.findByRole('heading', { name: 'Nothing in Bills yet.' })).toBeVisible();
    await press('4');
    expect(await screen.findByRole('region', { name: 'IDs drawer' })).toHaveFocus();
  });
});

describe('the waiting list', () => {
  it('keeps the keyboard on the paper moved to', async () => {
    await desk();
    rows()[0]!.focus();
    await press('ArrowDown');
    expect(rows()[1]).toHaveFocus();
    await press('End');
    expect(rows()[2]).toHaveFocus();
    await press('Home');
    expect(rows()[0]).toHaveFocus();
  });

  it('says that Enter files the paper', async () => {
    await desk();
    expect(rows()[0]).toHaveAccessibleDescription('Press Enter to file this paper.');
  });

  it('keeps the keyboard in the list after filing from it', async () => {
    await desk();
    rows()[0]!.focus();
    await press('Enter');
    await waitFor(() => expect(rows()).toHaveLength(2));
    await waitFor(() => expect(rows()[at()]).toHaveFocus());
  });
});

describe('after a word', () => {
  it('stays with the sentence, where the numbers and Enter still work', async () => {
    await desk(1);
    screen.getAllByRole('textbox')[0]!.focus();
    await press('Enter');
    expect(document.querySelector('.say')).toHaveFocus();
    await press('5');
    expect(document.querySelector('.say .chip')).toHaveTextContent('Medical');
  });
});

describe('a layer', () => {
  it('takes the keyboard back when the button holding it is removed', async () => {
    function Layer({ note }: { note: boolean }) {
      const layer = useLayer(() => {});
      return <div data-testid="layer" {...layer}>{note && <button type="button">Dismiss</button>}</div>;
    }
    const { rerender } = render(<Layer note />);
    screen.getByRole('button').focus();
    await act(async () => rerender(<Layer note={false} />));
    expect(screen.getByTestId('layer')).toHaveFocus();
  });
});

describe('large text', () => {
  const styles: string = readFileSync('src/styles/global.css', 'utf8');
  it('lets the drawer words grow, in three columns', () => {
    expect(styles).toMatch(/@container \(max-width: 48rem\) \{\s+\.cabinet \{ grid-template-columns: repeat\(3,[^]*?\.label \{ font-size: var\(--text-sm\); \}/);
  });
  it('keeps the help line', () => {
    expect(styles).toContain(":root[style*='font-size'] .hint { display: block; }");
  });
});

describe('a paper that finishes reading in front of you', () => {
  it('is said', async () => {
    const [one] = many(1);
    const core = installFakeCore({ inbox: [{ ...one!, view: { ...one!.view, ocrState: 'running' } }] });
    render(<App />);
    await screen.findByText(/Reading this/);
    const said = () => [...document.querySelectorAll('[aria-live="polite"]')].map((el) => el.textContent).join(' ');
    expect(said()).not.toContain('This is a');
    await act(() => core.finishReading(one!.view.id));
    await waitFor(() => expect(said()).toContain('This is a'));
  });
});
