import { withoutSecrets } from './model';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { SAMPLE_POSTER, SAMPLE_QR, sampleCodes, sampleDrop, sampleNames, type FakeQr } from '../../dev/fakeQr';
import { installFakeCore } from '../../dev/fakeCore';
import { clearDrop, offerDrop } from './drop';
import { addressParts, alike, find, fullName, markWords, plainDetails, sentence, visible } from './model';
import { QrView } from './QrView';

// jsdom has no canvas; the pictures are looked at in the browser visits.
beforeEach(() => void vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null));

afterEach(() => {
  cleanup();
  clearDrop();
  clearMocks();
});

const records = () => sampleCodes().map((code) => code.record);
const said = (code: FakeQr) => sentence(code.record).map((part) => (Array.isArray(part) ? part[0] : part)).join('');

function open(qr: FakeQr[] = sampleCodes()) {
  const core = installFakeCore({ qr });
  const onClose = vi.fn();
  const onAddFiles = vi.fn();
  render(<QrView onClose={onClose} onAddFiles={onAddFiles} />);
  return { core, onClose, onAddFiles };
}

const field = () => screen.findByRole('searchbox', { name: 'Find a code by name, app or kind' });
const press = (key: string) => fireEvent.keyDown(document.activeElement ?? document.body, { key });
async function type(text: string) {
  const input = await field();
  input.focus();
  fireEvent.change(input, { target: { value: text } });
  return input;
}

describe('the sentence', () => {
  it('says what each kind is', () => {
    expect(said(SAMPLE_QR.titaPay)).toBe('This is Tita Sample’s payment code for Sample Pay.');
    expect(said(SAMPLE_QR.store)).toBe('This is Corner Store Sample’s payment code for Sample Pay, set to PHP 150.00.');
    expect(said(SAMPLE_QR.wifi)).toBe('This is the Wi-Fi code for Home Sample.');
    expect(said(SAMPLE_QR.ticket)).toBe('This is a ticket or pass for Sample Ferry.');
    expect(said(SAMPLE_QR.link)).toBe('This is a link from Sample School.');
    expect(said(SAMPLE_QR.contact)).toBe('This is Kuya Example’s contact card.');
    expect(said(SAMPLE_QR.event)).toBe('This is an event code for Sample Reunion.');
    expect(said(SAMPLE_QR.login)).toBe('This is a login code for Sample Mail.');
    expect(sentence({ ...SAMPLE_QR.blurry.record, person_label: null })).toEqual(['Ligpit can’t tell what this code is.']);
  });
});

describe('finding', () => {
  it('matches name, app, kind and masked digits, and knows codes that look alike', () => {
    expect(find(records(), 'tita').map((r) => r.sha256)).toEqual(['tita-pay', 'tita-bank']);
    expect(find(records(), 'tita bank').map((r) => r.sha256)).toEqual(['tita-bank']);
    expect(find(records(), '7719').map((r) => r.sha256)).toEqual(['tita-bank']);
    expect(find(records(), 'wi-fi').map((r) => r.sha256)).toEqual(['home-wifi']);
    expect(alike(records(), SAMPLE_QR.titaPay.record)).toHaveLength(2);
  });

  it('marks the true site of an address and writes out hidden characters', () => {
    expect(addressParts(SAMPLE_QR.trick.codes[0]!.link!)).toEqual(['http://courier.example@', 'parcel.invalid', '/track/sample']);
    expect(visible('a\u202eb c')).toBe('a%E2%80%AEb%20c');
  });
});

describe('the QR view', () => {
  it('opens the code on the whole screen from a name and Enter, and Esc goes back', async () => {
    const { onClose } = open();
    const input = await type('corner');
    press('Enter');
    const full = await screen.findByRole('dialog', { name: 'Corner Store Sample · Sample Pay' });
    expect(within(full).getByText('Fixed amount PHP 150.00')).toBeTruthy();
    press('Escape');
    expect(screen.queryByRole('dialog', { name: 'Corner Store Sample · Sample Pay' })).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(input));
    press('Escape');
    expect((input as HTMLInputElement).value).toBe('');
    press('Escape');
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('puts the person in the search field as soon as the view opens', async () => {
    open();
    const input = await field();
    await waitFor(() => expect(document.activeElement).toBe(input));
  });

  it('never fills the screen with a row that was left while its picture was still being read', async () => {
    open([SAMPLE_QR.store, SAMPLE_QR.wifi]);
    const core = (window as unknown as { __TAURI_INTERNALS__: { invoke: (...args: unknown[]) => Promise<unknown> } }).__TAURI_INTERNALS__;
    const invoke = core.invoke;
    let release = () => {};
    const gate = new Promise<void>((done) => (release = done));
    core.invoke = async (...args) => {
      if (args[0] === 'qr_open') await gate;
      return invoke(...args);
    };
    const row = await screen.findByRole('button', { name: /Corner Store Sample/ });
    row.focus();
    press('Enter');
    press('ArrowDown');
    await act(async () => release());
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('never draws the whole of a picture that also holds a sign-in code', async () => {
    const poster = { record: SAMPLE_POSTER.record, codes: [SAMPLE_POSTER.codes[0]!, SAMPLE_QR.login.codes[0]!] };
    const { core } = open([poster]);
    await waitFor(() => expect(screen.getAllByText('Sealed')).toHaveLength(2));
    // Only this paper's pictures: a late read from the test before is not what is looked for.
    expect(core.called('qr_image').filter((args) => args.sha256 === poster.record.sha256)).toEqual([]);
  });

  it('opens the chosen row with Enter', async () => {
    open();
    await type('kuya');
    press('ArrowDown');
    await waitFor(() => expect(document.activeElement?.className).toContain('qr-row'));
    press('Enter');
    await screen.findByRole('dialog', { name: 'Kuya Example' });
  });

  it('asks which one when two codes look alike, and arrows swap them', async () => {
    open();
    await type('tita');
    press('Enter');
    await screen.findByRole('dialog', { name: '2 codes are named Tita Sample. Which one?' });
    press('2');
    await screen.findByRole('dialog', { name: 'Tita Sample · Example Bank' });
    press('ArrowRight');
    await screen.findByRole('dialog', { name: 'Tita Sample · Sample Pay' });
  });

  it('does not draw or open a login code before the warning is answered', async () => {
    const { core } = open();
    await type('sample mail');
    press('Enter');
    expect(screen.getByText(/Anyone who scans this/)).toBeTruthy();
    const button = screen.getByRole('button', { name: 'Show it anyway' });
    await waitFor(() => expect(document.activeElement).toBe(button));
    expect(screen.queryByRole('dialog', { name: 'Sample Mail' })).toBeNull();
    expect(core.called('qr_image').map((a) => a.sha256)).not.toContain('mail-login');
    await waitFor(() => expect((button as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(button);
    await screen.findByRole('dialog', { name: 'Sample Mail' });
  });

  it('shows only labels and masked details, even if a record carries more', async () => {
    const secret = 'made-up-password-123';
    const wifi = structuredClone(SAMPLE_QR.wifi);
    Object.assign(wifi.record, { password: secret, payload: `WIFI:P:${secret};;` });
    Object.assign(wifi.codes[0]!, { secret });
    open([wifi]);
    await type('home');
    await screen.findByText(/Ligpit does not write it down/);
    expect(document.body.innerHTML).not.toContain(secret);
    expect(find([wifi.record], secret)).toEqual([]);
    expect(JSON.stringify(sampleCodes())).not.toMatch(/password|secret=|WIFI:|otpauth/i);
  });

  it('shows a link in full and opens it only when asked, without sending the address', async () => {
    const { core } = open();
    await type('school');
    await screen.findByText(/The address:/);
    expect(document.querySelector('.qr-url')!.textContent).toBe('https://forms.school.example/enroll/2027?section=•••&ref=•••');
    expect(core.called('qr_open_link')).toEqual([]);
    fireEvent.click(screen.getByRole('button', { name: 'Open this link' }));
    await screen.findByText('Opened in your browser.');
    expect(core.called('qr_open_link')).toEqual([{ sha256: 'school', code: 0 }]);
  });

  it('lets one of several codes on a paper be picked', async () => {
    open([SAMPLE_POSTER]);
    await type('canteen');
    fireEvent.click(await screen.findByRole('button', { name: '2 Canteen Guest' }));
    expect(screen.getByText(/Ligpit does not write it down/)).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Show the code' }));
    await screen.findByRole('dialog', { name: 'Canteen Guest' });
  });

  it('says when a code cannot be read, and saves a kind and name typed by hand', async () => {
    const { core } = open([structuredClone(SAMPLE_QR.blurry)]);
    await screen.findByText('Ligpit could not read the code in this picture.');
    fireEvent.click(screen.getByRole('button', { name: 'Name it myself' }));
    fireEvent.click(screen.getByRole('button', { name: 'Payment' }));
    fireEvent.change(screen.getByRole('textbox', { name: 'Name' }), { target: { value: 'Lola Sample' } });
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Save' })));
    expect(core.called('qr_set_labels')).toEqual([{ sha256: 'blurry', kind: 'payment', personLabel: 'Lola Sample', appLabel: null }]);
    expect(await screen.findByRole('button', { name: /Lola Sample/ })).toBeTruthy();
  });

  it('says there are no codes yet and offers to add files', async () => {
    const { onAddFiles } = open([]);
    fireEvent.click(await screen.findByRole('button', { name: 'Add files' }));
    expect(onAddFiles).toHaveBeenCalledOnce();
  });

  it('says when the list cannot be read', async () => {
    installFakeCore({ qr: sampleCodes(), failures: { qr_list: 'indexFailed' } });
    render(<QrView onClose={() => {}} onAddFiles={() => {}} />);
    await screen.findByRole('button', { name: 'Try again' });
  });
});

describe('plain words', () => {
  it('leaves no technical field on screen', () => {
    expect(plainDetails(SAMPLE_QR.wifi.record)).toEqual(['Needs a password']);
    expect(plainDetails(SAMPLE_QR.login.record)).toEqual([]);
    expect(plainDetails(SAMPLE_QR.link.record)).toEqual([]);
    expect(plainDetails(SAMPLE_QR.store.record)).toEqual(['Port Ellery', 'Account number ends in 3105']);
    expect(plainDetails({ ...SAMPLE_QR.wifi.record, masked_details: ['security: nopass', 'brand new: thing'] })).toEqual(['No password needed']);
    expect(markWords(SAMPLE_QR.event.record)).toEqual(['Until 9 Jan 2027']);
  });
});

describe('names', () => {
  const names = () => sampleNames().map((code) => code.record);

  it('finds names with accents and in other scripts', () => {
    expect(find(names(), 'nina').map((r) => r.sha256)).toEqual(['nena']);
    expect(find(names(), '見本は').map((r) => r.sha256)).toEqual(['hanako']);
    expect(find(names(), 'سار').map((r) => r.sha256)).toEqual(['sara']);
    expect(find(names(), 'дар').map((r) => r.sha256)).toEqual(['darya']);
  });

  it('puts the typed name before a longer one that holds the same words', () => {
    expect(find(names(), 'maria sample')[0]!.sha256).toBe('maria-1');
  });

  it('tells two people with one name apart by the last digits', () => {
    const all = names();
    const maria = all.find((r) => r.sha256 === 'maria-1')!;
    expect(alike(all, maria)).toHaveLength(2);
    expect(fullName(all, maria)).toBe('Maria Sample · Sample Pay · ··6635');
    expect(fullName(all, all[0]!)).toBe('Aling Niña Peñafrancia · Sample Pay');
  });
});

describe('a pile of screenshots', () => {
  const drop = () => {
    const codes = sampleDrop();
    const undo = vi.fn(async () => {});
    offerDrop({ sha256s: codes.map((c) => c.record.sha256), undo });
    open(codes);
    return { undo };
  };

  it('counts each kind, holds out what needs a person, and Done leaves them filed', async () => {
    drop();
    const sorted = await screen.findByRole('dialog', { name: '11 screenshots sorted, 2 held out' });
    const counts = within(within(sorted).getByRole('list', { name: 'Sorted by kind' })).getAllByRole('listitem');
    expect(counts.map((item) => item.querySelector('b')!.textContent)).toEqual(['3', '1', '1', '1', '1', '1', '1']);
    expect(within(sorted).getByText(/Couldn’t be read/)).toBeTruthy();
    expect(within(sorted).getByText('Needs a name.')).toBeTruthy();
    await waitFor(() => expect(document.activeElement?.textContent).toBe('Done'));
    press('Escape');
    expect(screen.queryByRole('dialog', { name: /sorted/ })).toBeNull();
  });

  it('takes the whole drop back with one key', async () => {
    const { undo } = drop();
    await screen.findByRole('dialog', { name: /sorted/ });
    await act(async () => {
      fireEvent.keyDown(document.activeElement!, { key: 'z', ctrlKey: true });
    });
    expect(undo).toHaveBeenCalledOnce();
    expect(await screen.findAllByText('Undone. 11 screenshots were taken back.')).not.toHaveLength(0);
  });

  it('opens the name form for one that is held out', async () => {
    drop();
    fireEvent.click(await screen.findByRole('button', { name: 'Name it: Payment code ··9051' }));
    expect(await screen.findByRole('textbox', { name: 'Name' })).toBeTruthy();
  });
});

describe('changing the name or kind', () => {
  it('can be taken back with ⌘Z', async () => {
    const { core } = open();
    await type('school');
    fireEvent.click(await screen.findByRole('button', { name: 'Change the name or kind' }));
    fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'Teacher Sample' } });
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Save' })));
    expect(await screen.findByText('Name and kind saved.')).toBeTruthy();
    screen.getByRole('button', { name: 'Change the name or kind' }).focus();
    await act(async () => void fireEvent.keyDown(document.activeElement!, { key: 'z', metaKey: true }));
    expect(await screen.findByText('Taken back.')).toBeTruthy();
    const saves = core.calls.filter((call) => call.cmd === 'qr_set_labels');
    expect(saves).toHaveLength(2);
    expect((saves[1]!.args as { personLabel: unknown }).personLabel).toBe('Sample School');
  });
});

it('never writes out what may be a password or a key in an address', () => {
  expect(withoutSecrets('https://ana:hunter2@pay.example/r/9f8a7b6c5d4e3f2a1b0c9d8e?token=abc&x#key=zz')).toBe(
    'https://ana:•••@pay.example/r/•••?token=•••&•••#key=•••',
  );
  expect(withoutSecrets('https://shop.example/menu')).toBe('https://shop.example/menu');
});
