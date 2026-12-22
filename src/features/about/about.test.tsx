import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { AboutName } from './AboutName';

afterEach(cleanup);

const EXACT =
  "Salamat for using Ligpit. I make this on my own in the Philippines, where the cost of living keeps going up and some months are hard. Ligpit is free, and it will stay free. If it has made your life a little easier, any support means more to me than I can say. If you can't, that's okay. I'm glad it helped.";

const open = (onOpenLink = vi.fn()) => {
  render(<AboutName onOpenLink={onOpenLink} />);
  fireEvent.click(screen.getByRole('button', { name: 'About Ligpit' }));
  return onOpenLink;
};

describe('About', () => {
  it('shows the message exactly as written', () => {
    open();
    expect(screen.getByRole('dialog').querySelector('.about-letter')!.textContent).toBe(EXACT);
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
    expect(screen.getByRole('button', { name: 'About Ligpit' })).toHaveFocus();
    expect(outside).not.toHaveBeenCalled();
  });
});
