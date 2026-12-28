import { fireEvent, render, screen } from '@testing-library/react';
import { SnapDialog } from './SnapDialog';
import { SNAP_VIEWS, sampleModules } from './scenes';
import type { SnapView } from './types';

const show = (view: SnapView, mac = true) => {
  const calls = { onClose: vi.fn(), onNewCode: vi.fn(), onRetry: vi.fn() };
  render(<SnapDialog view={view} mac={mac} {...calls} />);
  return calls;
};

describe('the Phone Snap window', () => {
  it('starts the keyboard on Done, keeps Tab inside and closes on Escape', () => {
    const calls = show(SNAP_VIEWS['snap-waiting'][1]);
    const done = screen.getByRole('button', { name: /Done/ });
    expect(done).toHaveFocus();
    fireEvent.keyDown(done, { key: 'Tab' });
    expect(done).toHaveFocus();
    fireEvent.keyDown(done, { key: 'Escape' });
    expect(calls.onClose).toHaveBeenCalledOnce();
  });

  it('warns about a Wi-Fi someone else controls', () => {
    show(SNAP_VIEWS['snap-waiting'][1]);
    expect(screen.getByText('Only use this on a Wi-Fi you trust. Someone who controls it could take the photo.')).toBeInTheDocument();
  });

  it('offers a new code when the code has expired', () => {
    const calls = show(SNAP_VIEWS['snap-expired'][1]);
    const again = screen.getByRole('button', { name: 'Make a new code' });
    expect(again).toHaveFocus();
    fireEvent.click(again);
    expect(calls.onNewCode).toHaveBeenCalledOnce();
    expect(screen.getByRole('status')).toHaveTextContent('This code has expired.');
  });

  it('names what arrived and says where it is', () => {
    show(SNAP_VIEWS['snap-arrived'][1]);
    expect(screen.getByRole('list', { name: '3 photos arrived' }).children).toHaveLength(3);
    expect(screen.getByRole('status')).toHaveTextContent('3 photos arrived. They are waiting on your desk.');
  });

  it('shows no code without a network, and names the other way for the computer in use', () => {
    show({ step: 'noNetwork', qr: sampleModules(), arrived: [] }, false);
    expect(screen.queryByRole('img')).toBeNull();
    expect(screen.getByRole('status')).toHaveTextContent('Nearby Share or a USB cable');
  });
});
