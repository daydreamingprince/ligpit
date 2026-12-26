import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { entriesForVersion, parseChangelog } from '../../lib/changelog';
import { AboutName } from '../about/AboutName';
import { source } from './source';

const real = source.load;
afterEach(() => {
  cleanup();
  source.load = real;
});

const sample = () =>
  parseChangelog(`# T

## [0.2.0] - 2027-02-02

### Added

- <img src=x onerror=alert(1)> and **<b>bold</b>** and [notes](https://example.com/n)

### Known problems

- One problem.

### For developers

- Built things.

## [0.1.0] - 2027-01-09

### Added

- The first thing.
`).versions;

async function open(load?: typeof source.load) {
  if (load) source.load = load;
  render(<AboutName />);
  fireEvent.click(screen.getByRole('button', { name: /^About Ligpit/ }));
  await act(async () => {
    fireEvent.click(screen.getByRole('button', { name: 'What’s new' }));
  });
  return screen.getByRole('dialog', { name: 'What’s new' });
}

describe('What’s new', () => {
  it('opens from About with the bundled changelog and focus on the way back', async () => {
    // Loading the real module takes a turn or two.
    await import('../../lib/changelog');
    await open();
    expect(await screen.findByRole('heading', { level: 2, name: /Version 0\.1\.0/ })).toBeVisible();
    expect(screen.getByRole('button', { name: /^About Esc/ })).toHaveFocus();
    expect(entriesForVersion('0.1.0', { includeUnreleased: false }).map((e) => e.version)).toEqual(['0.1.0']);
    expect(screen.getByText(/Salamat for trying it\./)).toBeVisible();
  });

  it('goes back one step at a time on Escape, returning focus and letting no key through', async () => {
    const outside = vi.fn();
    window.addEventListener('keydown', outside);
    const dialog = await open(async () => sample());
    fireEvent.keyDown(dialog, { key: 'Enter' });
    fireEvent.keyDown(dialog, { key: 'Escape' });
    expect(screen.queryByRole('dialog', { name: 'What’s new' })).toBeNull();
    expect(screen.getByRole('button', { name: 'What’s new' })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.getByRole('button', { name: /^About Ligpit/ })).toHaveFocus();
    expect(outside).not.toHaveBeenCalled();
    window.removeEventListener('keydown', outside);
  });

  it('keeps Tab inside from the last heading jumped to', async () => {
    const dialog = await open(async () =>
      parseChangelog('# T\n\n## [0.2.0] - 2027-02-02\n\n### Added\n\n- One.\n\n### Fixed\n\n- Two.\n').versions,
    );
    await act(async () => {});
    const heading = await screen.findByRole('heading', { level: 3, name: 'Fixed' });
    heading.focus();
    fireEvent.keyDown(heading, { key: 'Tab' });
    expect(dialog).toContainElement(document.activeElement as HTMLElement);
    expect(heading).not.toHaveFocus();
  });

  it('opens the newest version, folds the older ones and the developer notes', async () => {
    await open(async () => sample());
    const newer = screen.getByRole('button', { name: /Version 0\.2\.0, 2 February 2027/ });
    const older = screen.getByRole('button', { name: /Version 0\.1\.0/ });
    expect(newer).toHaveAttribute('aria-expanded', 'true');
    expect(older).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('The first thing.')).toBeNull();
    fireEvent.click(older);
    expect(screen.getByText('The first thing.')).toBeVisible();
    expect(screen.getByText('Built things.')).not.toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /Known problems/ }));
    expect(screen.getByRole('heading', { name: 'Known problems' })).toHaveFocus();
  });

  it('shows HTML as plain text and a link as words with its address', async () => {
    const dialog = await open(async () => sample());
    expect(dialog.querySelector('img, b, a')).toBeNull();
    expect(dialog).toHaveTextContent('<img src=x onerror=alert(1)> and <b>bold</b> and notes (https://example.com/n)');
  });

  it('says so when there is nothing to list', async () => {
    await open(async () => []);
    expect(screen.getByRole('heading', { name: 'Nothing to list yet' })).toBeVisible();
  });

  it('says so in one sentence when the changelog cannot be read', async () => {
    await open(() => Promise.reject(new Error('line 3: bad')));
    expect(screen.getByRole('alert')).toHaveTextContent('Ligpit couldn’t read the list of changes in this copy of the app.');
    expect(screen.getByRole('button', { name: /^About Esc/ })).toHaveFocus();
  });
});
