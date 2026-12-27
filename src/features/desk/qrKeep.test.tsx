import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it } from 'vitest';
import App from '../../App';
import { installFakeCore, type Scenario } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';

afterEach(() => {
  cleanup();
  clearMocks();
});

async function open(scenario: Scenario) {
  const core = installFakeCore(scenario);
  render(<App />);
  await screen.findByRole('button', { name: /File it|Fill it in/ });
  return core;
}

describe('Put it in QR codes on the desk', () => {
  it('keeps a waiting code picture with Undo and does not read the picture again', async () => {
    const core = await open({ inbox: [fake(1, 'receipt', { hasQrCode: true })] });
    const button = await screen.findByRole('button', { name: 'Put it in QR codes' });
    expect(button).toHaveClass('remove-ask');
    await act(async () => fireEvent.click(button));
    await waitFor(() => expect(core.called('qr_keep')).toEqual([{ id: 1 }]));
    expect(screen.queryByRole('button', { name: 'Put it in QR codes' })).toBeNull();
    expect(core.called('qr_open')).toEqual([]);
    expect(core.called('qr_image')).toEqual([]);
    expect((await screen.findAllByText('Moved to QR codes.')).length).toBeGreaterThan(0);
    await waitFor(() => expect(document.activeElement).toHaveClass('win'));

    const undo = screen.getByRole('button', { name: /Undo/ });
    await act(async () => fireEvent.click(undo));
    await waitFor(() => expect(core.called('undo_filing')).toEqual([{ id: 1 }]));
    expect(await screen.findByRole('button', { name: 'Put it in QR codes' })).toBeTruthy();
  });

  it('offers the link only for an Inbox picture whose code check found a readable code', async () => {
    await open({ inbox: [fake(1, 'receipt')] });
    expect(screen.queryByRole('button', { name: 'Put it in QR codes' })).toBeNull();
    cleanup();
    clearMocks();
    await open({ inbox: [fake(1, 'bill', { hasQrCode: true })] });
    expect(screen.queryByRole('button', { name: 'Put it in QR codes' })).toBeNull();
    cleanup();
    clearMocks();
    await open({ inbox: [fake(1, 'receipt', { hasQrCode: true, ext: 'pdf' })] });
    expect(screen.queryByRole('button', { name: 'Put it in QR codes' })).toBeNull();
  });

  it('moves focus to the next waiting picture with a code, or back to the desk', async () => {
    await open({
      inbox: [fake(1, 'receipt', { hasQrCode: true }), fake(2, 'receipt', { hasQrCode: true })],
    });
    await act(async () => fireEvent.click(await screen.findByRole('button', { name: 'Put it in QR codes' })));
    await waitFor(() => expect(document.activeElement).toHaveClass('qr-keep-ask'));
    expect(screen.getByRole('button', { name: 'Put it in QR codes' })).toHaveFocus();
  });

  it('shows a refusal in plain words and leaves the picture on the desk', async () => {
    const core = await open({ inbox: [fake(1, 'receipt', { hasQrCode: true })], failures: { qr_keep: 'notPicture' } });
    await act(async () => fireEvent.click(await screen.findByRole('button', { name: 'Put it in QR codes' })));
    expect((await screen.findAllByText('Only pictures can go to QR codes.')).length).toBeGreaterThan(0);
    expect(screen.getByRole('button', { name: 'Put it in QR codes' })).toBeTruthy();
    expect(core.called('undo_filing')).toEqual([]);
  });

  it('asks once when the link is pressed twice before the answer, and does not file it meanwhile', async () => {
    const core = await open({ inbox: [fake(1, 'receipt', { hasQrCode: true })] });
    const release = core.hold('qr_keep');
    const button = await screen.findByRole('button', { name: 'Put it in QR codes' });
    fireEvent.click(button);
    fireEvent.click(button);
    fireEvent.click(screen.getByRole('button', { name: /File it/ }));
    await act(async () => release());
    expect((await screen.findAllByText('Moved to QR codes.')).length).toBeGreaterThan(0);
    await act(async () => {});
    expect(core.called('qr_keep')).toHaveLength(1);
    expect(core.called('file_file')).toEqual([]);
    expect(screen.getByRole('button', { name: /Undo/ })).toBeTruthy();
  });
});
