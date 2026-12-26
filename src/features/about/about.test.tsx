import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { version } from '../../../package.json';
import type { UpdateSource } from '../update/state';
import { AboutName } from './AboutName';

afterEach(cleanup);

const EXACT =
  "Salamat for using Ligpit. I make this on my own in the Philippines, where the cost of living keeps going up and some months are hard. Ligpit is free, and it will stay free. If it has made your life a little easier, any support means more to me than I can say. If you can't, that's okay. I'm glad it helped.";

const open = (onOpenLink = vi.fn()) => {
  render(<AboutName onOpenLink={onOpenLink} />);
  fireEvent.click(screen.getByRole('button', { name: /^About Ligpit/ }));
  return onOpenLink;
};

describe('the name button', () => {
  it('shows the version beside the name in one button and says both', () => {
    render(<AboutName />);
    const button = screen.getByRole('button', { name: `About Ligpit, version ${version}` });
    expect(screen.getAllByRole('button')).toHaveLength(1);
    expect(button).toHaveAttribute('aria-haspopup', 'dialog');
    const mark = button.querySelector('.about-name-mark');
    const number = button.querySelector('.about-name-version');
    expect(mark).not.toBeNull();
    expect(number).toBeVisible();
    expect(number).toHaveTextContent(version);
    expect(mark!.previousSibling?.textContent).toBe('Ligpit');
    expect(mark!.compareDocumentPosition(number!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('opens About when the version number is clicked and returns focus to the button', () => {
    render(<AboutName />);
    const button = screen.getByRole('button', { name: `About Ligpit, version ${version}` });
    fireEvent.click(button.querySelector('.about-name-version')!);
    const dialog = screen.getByRole('dialog');
    expect(dialog).toBeVisible();
    expect(dialog.querySelector('.about-version')).toHaveTextContent(`Version ${version}`);
    fireEvent.keyDown(dialog.querySelector('.about-close')!, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(button).toHaveFocus();
  });

  it('shows the running version, never the one waiting for the next open', () => {
    const updates: UpdateSource = {
      getState: () => ({
        phase: { kind: 'ready', version: '9.9.9', choice: 'nextOpen' },
        checking: true,
        asked: true,
        lastChecked: null,
        look: 'none',
        papersBusy: false,
      }),
      subscribe: () => () => {},
      send: () => {},
    };
    render(<AboutName updates={updates} />);
    const button = screen.getByRole('button', { name: `About Ligpit, version ${version}` });
    expect(button.querySelector('.about-name-version')).toHaveTextContent(version);
    expect(button).not.toHaveTextContent('9.9.9');
  });
});

describe('About', () => {
  it('shows the message exactly as written', () => {
    open();
    expect(screen.getByRole('dialog').querySelector('.about-letter')!.textContent).toBe(EXACT);
  });

  it('says plainly that files never leave and that a synced folder is copied by its service', () => {
    open();
    expect(screen.getByRole('dialog').querySelector('.about-private')!.textContent).toBe(
      'Ligpit never sends your files anywhere. If your folder syncs to a cloud service, that service copies them.',
    );
  });

  it('asks for each link by name and shows its address', () => {
    const onOpenLink = open();
    fireEvent.click(screen.getByRole('button', { name: 'Support Ligpit' }));
    fireEvent.click(screen.getByRole('button', { name: 'See the source' }));
    expect(onOpenLink.mock.calls).toEqual([['support'], ['source']]);
    expect(screen.getByText('https://github.com/sponsors/daydreamingprince')).toBeVisible();
    expect(screen.getByText('https://github.com/daydreamingprince/ligpit')).toBeVisible();
  });

  it('says plainly when the browser could not be opened', async () => {
    const onOpenLink = vi.fn().mockRejectedValue(new Error('no browser'));
    open(onOpenLink);
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Support Ligpit' }));
    });
    expect(await screen.findByText("Couldn't open your browser. You can copy the address.")).toBeVisible();
  });

  it('closes on Escape, gives focus back and lets no key through', () => {
    const outside = vi.fn();
    window.addEventListener('keydown', outside);
    open();
    fireEvent.keyDown(screen.getByRole('button', { name: /Close/ }), { key: 'Escape' });
    window.removeEventListener('keydown', outside);
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.getByRole('button', { name: /^About Ligpit/ })).toHaveFocus();
    expect(outside).not.toHaveBeenCalled();
  });
});
