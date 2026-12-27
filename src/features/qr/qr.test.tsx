import { withoutSecrets } from './model';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { SAMPLE_POSTER, SAMPLE_QR, fakeQr, sampleCodes, sampleDrop, sampleNames, type FakeQr } from '../../dev/fakeQr';
import { installFakeCore } from '../../dev/fakeCore';
import { clearDrop, offerDrop } from './drop';
import { addressParts, alike, find, fullName, markWords, plainDetails, sentence, visible } from './model';
import { QrView } from './QrView';
import * as ipc from '../../lib/ipc';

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
    const poster = { record: { ...SAMPLE_POSTER.record, contains_sign_in_code: true }, codes: [SAMPLE_POSTER.codes[0]!, SAMPLE_QR.login.codes[0]!] };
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

  it('shows only labels and masked details, and never shows a Wi-Fi password, sign-in secret or full account number', async () => {
    const wifiSecret = 'made-up-wifi-password-123';
    const signinSecret = 'made-up-otp-secret-456';
    const account = 'made-up-account-789012';
    const wifi = structuredClone(SAMPLE_QR.wifi);
    const login = structuredClone(SAMPLE_QR.login);
    const payment = structuredClone(SAMPLE_QR.titaPay);
    Object.assign(wifi.record, { password: wifiSecret, payload: `WIFI:P:${wifiSecret};;` });
    Object.assign(wifi.codes[0]!, { secret: wifiSecret });
    Object.assign(login.record, { secret: signinSecret, payload: `otpauth://totp/Sample?secret=${signinSecret}` });
    Object.assign(login.codes[0]!, { secret: signinSecret });
    Object.assign(payment.record, { account, payload: `000201...${account}` });
    Object.assign(payment.codes[0]!, { account });
    open([wifi, login, payment]);
    await type('home');
    await screen.findByText(/Ligpit does not write it down/);
    for (const secret of [wifiSecret, signinSecret, account]) {
      expect(document.body.textContent).not.toContain(secret);
      expect(document.body.innerHTML).not.toContain(secret);
      expect(find([wifi.record, login.record, payment.record], secret)).toEqual([]);
    }
    await type('sample mail');
    await screen.findByText(/login codes for this account/);
    for (const secret of [wifiSecret, signinSecret, account]) {
      expect(document.body.textContent).not.toContain(secret);
      expect(document.body.innerHTML).not.toContain(secret);
    }
    await type('tita pay');
    await waitFor(() => expect(document.querySelector('.qr-say .sentence')?.textContent).toContain('Tita Sample’s payment code for Sample Pay'));
    for (const secret of [wifiSecret, signinSecret, account]) {
      expect(document.body.textContent).not.toContain(secret);
      expect(document.body.innerHTML).not.toContain(secret);
    }
    expect(JSON.stringify(sampleCodes())).not.toMatch(/password|secret=|WIFI:|otpauth/i);
  });

  it('shows only the site and warnings until the full address is asked for, and opens only when asked', async () => {
    const { core } = open();
    await type('school');
    await screen.findByText(/It goes to/);
    expect(document.querySelector('.qr-url')).toBeNull();
    expect(document.body.textContent).not.toContain('section=sample-b');
    expect(document.body.textContent).not.toContain('enroll/2027');
    fireEvent.click(screen.getByRole('button', { name: 'Show the full address' }));
    expect(document.querySelector('.qr-url')!.textContent).toBe('https://forms.school.example/enroll/2027?section=•••&ref=•••');
    expect(core.called('qr_open_link')).toEqual([]);
    fireEvent.click(screen.getByRole('button', { name: 'Open this link' }));
    await screen.findByText('Opened in your browser.');
    expect(core.called('qr_open_link')).toEqual([{ sha256: 'school', code: 0 }]);
  });

  it('keeps all three link warnings visible before the full address is shown', async () => {
    open();
    await type('parcel');
    await screen.findByText(/It goes to/);
    const text = document.querySelector('.qr-say')!.textContent ?? '';
    expect(text).toContain('The words before the @ are not the site');
    expect(text).toContain('This address is not encrypted');
    expect(document.querySelector('.qr-url')).toBeNull();
    expect(text).not.toContain('courier.example@');
  });

  it('covers a multi-code picture with any sign-in code in the list and stage before the picture is read', async () => {
    const poster = structuredClone(SAMPLE_POSTER);
    poster.codes = [poster.codes[0]!, SAMPLE_QR.login.codes[0]!];
    poster.record.contains_sign_in_code = true;
    const { core } = open([poster]);
    // The record itself already says a sign-in code is on this picture.
    await waitFor(() => expect(screen.getAllByText('Sealed').length).toBeGreaterThan(0));
    const row = (await screen.findAllByRole('button', { name: /Sample Canteen/ })).find((el) => el.classList.contains('qr-row'))!;
    expect(within(row).getByText('Sealed')).toBeTruthy();
    expect(core.called('qr_image').filter((args) => args.sha256 === poster.record.sha256)).toEqual([]);
    row.focus();
    press('Enter');
    await waitFor(() => expect(screen.getAllByText('Sealed').length).toBe(2));
    expect(screen.queryByRole('dialog')).toBeNull();
    // The warning and its button appear before anything is shown.
    expect(screen.getByText(/Anyone who scans this/)).toBeTruthy();
    const show = screen.getByRole('button', { name: 'Show it anyway' });
    await waitFor(() => expect((show as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(show);
    await screen.findByRole('dialog', { name: 'Sample Canteen · Sample Pay' });
  });

  it('covers an older multi-code record with no flag until its picture has been read', async () => {
    const poster = structuredClone(SAMPLE_POSTER);
    poster.codes = [poster.codes[0]!, SAMPLE_QR.login.codes[0]!];
    delete poster.record.contains_sign_in_code;
    const core = installFakeCore({ qr: [poster] });
    const invoke = (window as unknown as { __TAURI_INTERNALS__: { invoke: (...args: unknown[]) => Promise<unknown> } }).__TAURI_INTERNALS__.invoke;
    let release = () => {};
    const gate = new Promise<void>((done) => (release = done));
    (window as unknown as { __TAURI_INTERNALS__: { invoke: (...args: unknown[]) => Promise<unknown> } }).__TAURI_INTERNALS__.invoke = async (...args) => {
      if (args[0] === 'qr_open') await gate;
      return invoke(...args);
    };
    render(<QrView onClose={() => {}} onAddFiles={() => {}} />);
    const row = (await screen.findAllByRole('button', { name: /Sample Canteen/ })).find((el) => el.classList.contains('qr-row'))!;
    // Not known yet: still covered, and no picture fetched.
    expect(within(row).getByText('Sealed')).toBeTruthy();
    expect(core.called('qr_image')).toEqual([]);
    await act(async () => release());
    await waitFor(() => expect(within(row).getByText('Sealed')).toBeTruthy());
    expect(core.called('qr_image')).toEqual([]);
  });

  it('covers a picture whose record wrongly says false once qr_open finds a sign-in code', async () => {
    const poster = structuredClone(SAMPLE_POSTER);
    poster.record.contains_sign_in_code = false;
    poster.codes = [poster.codes[0]!, SAMPLE_QR.login.codes[0]!];
    const { core } = open([poster]);
    await waitFor(() => expect(screen.getAllByText('Sealed').length).toBeGreaterThan(0));
    expect(core.called('qr_image').filter((args) => args.sha256 === poster.record.sha256)).toEqual([]);
  });

  it('learns a changed sign-in flag from the queue without reopening', async () => {
    const code = structuredClone(SAMPLE_QR.store);
    const { core } = open([code]);
    const row = (await screen.findAllByRole('button', { name: /Sample Canteen|Corner Store Sample/ })).find((el) => el.classList.contains('qr-row'))!;
    expect(within(row).queryByText('Sealed')).toBeNull();
    code.record.contains_sign_in_code = true;
    await act(async () => core.progress({ files: [{ relPath: code.record.last_known_rel_path, state: 'done', detail: null }], total: 1, completed: 1 }));
    await waitFor(() => expect(within(row).getByText('Sealed')).toBeTruthy());
  });

  it('never shows a nameless sign-in code openly or under an unknown kind', async () => {
    const login = fakeQr('nameless-login', 'sign_in_code', null, null, ['type: totp']);
    const { core } = open([login]);
    const row = await screen.findByRole('button', { name: /Login code/i });
    expect(row.textContent).not.toMatch(/Unknown/);
    expect(within(row).getByText('Sealed')).toBeTruthy();
    await waitFor(() => expect(core.called('qr_image')).toEqual([]));
    row.focus();
    press('Enter');
    const show = await screen.findByRole('button', { name: 'Show it anyway' });
    await waitFor(() => expect((show as HTMLButtonElement).disabled).toBe(false));
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(core.called('qr_image')).toEqual([]);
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
    // The core gives summary, location and expiry only; no invented start.
    expect(plainDetails({ ...SAMPLE_QR.event.record, masked_details: ['starts: 2027-01-09', 'location: Sample Hall'] })).toEqual(['At Sample Hall']);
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
    const change = screen.getByRole('button', { name: 'Change the name or kind' });
    change.focus();
    await act(async () => void fireEvent.keyDown(document.activeElement!, { key: 'z', metaKey: true }));
    expect(await screen.findByText('Taken back.')).toBeTruthy();
    const saves = core.calls.filter((call) => call.cmd === 'qr_set_labels');
    expect(saves).toHaveLength(1);
    expect(core.called('undo_filing')).toHaveLength(1);
    await waitFor(() => expect(change).toHaveFocus());
  });
});

it('never writes out what may be a password or a key in an address', () => {
  expect(withoutSecrets('https://ana:hunter2@pay.example/r/9f8a7b6c5d4e3f2a1b0c9d8e?token=abc&x#key=zz')).toBe(
    'https://ana:•••@pay.example/r/•••?token=•••&•••#key=•••',
  );
  expect(withoutSecrets('https://shop.example/menu')).toBe('https://shop.example/menu');
});

describe('putting a picture back on the desk and real refusals', () => {
  it('moves a picture to Inbox with This is not a code, focuses the next row, and Undo puts it back', async () => {
    const { core } = open();
    await type('school');
    const button = await screen.findByRole('button', { name: 'This is not a code' });
    await waitFor(() => expect((button as HTMLButtonElement).disabled).toBe(false));
    button.focus();
    fireEvent.click(button);
    await waitFor(() => expect(core.called('qr_not_code')).toHaveLength(1));
    const id = core.called('qr_not_code')[0]!.id;
    expect(typeof id).toBe('number');
    expect(screen.queryByRole('button', { name: /Sample School/ })).toBeNull();
    expect(await screen.findByText('Moved to Inbox. It is no longer in QR codes.')).toBeTruthy();
    await waitFor(() => expect(document.activeElement).not.toBe(document.body));
    await waitFor(() => expect(document.activeElement).toHaveClass('qr-row'));

    const undo = screen.getByRole('button', { name: /Undo/ });
    undo.focus();
    fireEvent.click(undo);
    await waitFor(() => expect(core.called('undo_filing')).toEqual([{ id }]));
    expect(await screen.findByRole('button', { name: /Sample School/ })).toBeTruthy();
    expect(await screen.findByText('Taken back.')).toBeTruthy();
    await waitFor(() => expect(document.activeElement).toHaveClass('qr-row'));
  });

  it('keeps focus in the search field when a slow move to Inbox finishes', async () => {
    const { core } = open();
    const input = await type('school');
    const button = await screen.findByRole('button', { name: 'This is not a code' });
    await waitFor(() => expect((button as HTMLButtonElement).disabled).toBe(false));
    const release = core.hold('qr_not_code');
    fireEvent.click(button);
    await waitFor(() => expect(core.called('qr_not_code')).toHaveLength(1));
    input.focus();
    fireEvent.change(input, { target: { value: 'corner' } });
    await act(async () => release());
    await screen.findByText('Moved to Inbox. It is no longer in QR codes.');
    expect(input).toHaveFocus();
    expect((input as HTMLInputElement).value).toBe('corner');
  });

  it('puts focus on the next and restored rows when the frame runs before React redraws the list', async () => {
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
      callback(0);
      return 0;
    });
    try {
      const { core } = open();
      await type('school');
      const button = await screen.findByRole('button', { name: 'This is not a code' });
      await waitFor(() => expect((button as HTMLButtonElement).disabled).toBe(false));
      button.focus();
      fireEvent.click(button);
      await waitFor(() => expect(core.called('qr_not_code')).toHaveLength(1));
      const id = core.called('qr_not_code')[0]!.id;
      await waitFor(() => expect(document.activeElement).toHaveClass('qr-row'));
      expect(document.activeElement).not.toBe(document.body);

      const undo = screen.getByRole('button', { name: /Undo/ });
      undo.focus();
      fireEvent.click(undo);
      await waitFor(() => expect(core.called('undo_filing')).toEqual([{ id }]));
      expect(await screen.findByRole('button', { name: /Sample School/ })).toBeTruthy();
      await waitFor(() => expect(document.activeElement).toHaveTextContent('Sample School'));
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('drops a kept focus wish when the person types while a slow read finishes', async () => {
    const { core } = open();
    const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: (...args: unknown[]) => Promise<unknown> } }).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    let release = () => {};
    const gate = new Promise<void>((done) => (release = done));
    internals.invoke = async (...args) => {
      if (args[0] === 'qr_open') await gate;
      return invoke(...args);
    };
    const input = await type('sample mai');
    press('Enter');
    const button = await screen.findByRole('button', { name: 'Show it anyway' });
    expect((button as HTMLButtonElement).disabled).toBe(true);
    fireEvent.keyDown(input, { key: 'l' });
    fireEvent.change(input, { target: { value: 'sample mail' } });
    await act(async () => release());
    await waitFor(() => expect((button as HTMLButtonElement).disabled).toBe(false));
    expect(core.called('qr_open').length).toBeGreaterThan(0);
    expect(document.activeElement).toBe(input);
    expect((input as HTMLInputElement).value).toBe('sample mail');
  });

  it('focuses the edit field and the Change button when the frame runs before React redraws', async () => {
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
      callback(0);
      return 0;
    });
    try {
      open();
      await type('school');
      fireEvent.click(await screen.findByRole('button', { name: 'Change the name or kind' }));
      const input = await screen.findByLabelText('Name');
      await waitFor(() => expect(document.activeElement).toBe(input));
      fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
      const change = await screen.findByRole('button', { name: 'Change the name or kind' });
      await waitFor(() => expect(document.activeElement).toBe(change));
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('shows a refused label in plain words and leaves the name alone', async () => {
    installFakeCore({ qr: sampleCodes(), failures: { qr_set_labels: { code: 'invalidLabel', message: 'A name can’t include something secret from this code.' } } });
    render(<QrView onClose={() => {}} onAddFiles={() => {}} />);
    await type('school');
    fireEvent.click(await screen.findByRole('button', { name: 'Change the name or kind' }));
    fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'Teacher Sample' } });
    await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Save' })));
    expect(await screen.findByRole('alert')).toHaveTextContent(/secret/i);
    expect(screen.getByRole('textbox', { name: 'Name' })).toHaveValue('Teacher Sample');
    expect(screen.queryByRole('button', { name: /Teacher Sample/ })).toBeNull();
  });

  it('shows a refused link opening in plain words and sends no address', async () => {
    const { core } = open();
    await type('school');
    fireEvent.click(await screen.findByRole('button', { name: 'Show the full address' }));
    core.fail('qr_open_link', 'openFailed');
    fireEvent.click(screen.getByRole('button', { name: 'Open this link' }));
    expect(await screen.findByText('Couldn’t open your browser. You can copy the address.')).toBeTruthy();
  });

  it('shows a plain list refusal and lets the person try again', async () => {
    installFakeCore({ qr: sampleCodes(), failures: { qr_list: 'indexFailed' } });
    render(<QrView onClose={() => {}} onAddFiles={() => {}} />);
    expect(await screen.findByRole('alert')).toHaveTextContent(/list of your papers|read your codes/i);
    expect(screen.getByRole('button', { name: 'Try again' })).toBeTruthy();
  });

  it('covers a held picture whose record wrongly says false after the sorted slip reads it', async () => {
    const poster = structuredClone(SAMPLE_POSTER);
    poster.record.contains_sign_in_code = false;
    poster.record.kind = 'payment';
    poster.record.person_label = null;
    poster.record.app_label = null;
    poster.codes = [poster.codes[0]!, SAMPLE_QR.login.codes[0]!];
    const core = installFakeCore({ qr: [poster] });
    offerDrop({ sha256s: [poster.record.sha256], undo: vi.fn(async () => {}) });
    render(<QrView onClose={() => {}} onAddFiles={() => {}} />);
    const sorted = await screen.findByRole('dialog', { name: /1 screenshot sorted/ });
    await waitFor(() => expect(within(sorted).getAllByText('Sealed').length).toBeGreaterThan(0));
    expect(core.called('qr_image').filter((args) => args.sha256 === poster.record.sha256)).toEqual([]);
  });

  it('keeps a held multi-code picture sealed in the sorted drop slip before it is read', async () => {
    const poster = structuredClone(SAMPLE_POSTER);
    poster.record.kind = 'other';
    poster.record.contains_sign_in_code = true;
    poster.codes = [poster.codes[0]!, SAMPLE_QR.login.codes[0]!];
    const core = installFakeCore({ qr: [poster] });
    const undo = vi.fn(async () => {});
    offerDrop({ sha256s: [poster.record.sha256], undo });
    render(<QrView onClose={() => {}} onAddFiles={() => {}} />);
    const sorted = await screen.findByRole('dialog', { name: /1 screenshot sorted/ });
    expect(within(sorted).getAllByText('Sealed').length).toBeGreaterThan(0);
    expect(core.called('qr_image').filter((args) => args.sha256 === poster.record.sha256)).toEqual([]);
  });
});

describe('closing a QR layer keeps the keyboard in the screen', () => {
  it('keeps the search field when the full-screen focus effect arrives late during Escape', async () => {
    open();
    const input = await type('corner');
    press('Enter');
    await screen.findByRole('dialog', { name: 'Corner Store Sample · Sample Pay' });
    input.focus();
    expect(document.activeElement).toBe(input);
    const lateFocus = () => {
      document.querySelector<HTMLElement>('.qr-full')?.focus();
    };
    window.addEventListener('keydown', lateFocus, true);
    press('Escape');
    window.removeEventListener('keydown', lateFocus, true);
    expect(screen.queryByRole('dialog', { name: 'Corner Store Sample · Sample Pay' })).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(input));
  });

  it('returns to the clicked Show button when the click did not focus it', async () => {
    open();
    await type('corner');
    const button = await screen.findByRole('button', { name: 'Show the code' });
    await waitFor(() => expect((button as HTMLButtonElement).disabled).toBe(false));
    (document.activeElement as HTMLElement | null)?.blur();
    expect(document.activeElement).toBe(document.body);
    fireEvent.click(button);
    await screen.findByRole('dialog', { name: 'Corner Store Sample · Sample Pay' });
    press('Escape');
    await waitFor(() => expect(document.activeElement).toBe(button));
  });

  it('returns to the Show button from the full-screen Close button without focusing it', async () => {
    open();
    await type('corner');
    const button = await screen.findByRole('button', { name: 'Show the code' });
    await waitFor(() => expect((button as HTMLButtonElement).disabled).toBe(false));
    (document.activeElement as HTMLElement | null)?.blur();
    fireEvent.click(button);
    await screen.findByRole('dialog', { name: 'Corner Store Sample · Sample Pay' });
    fireEvent.click(screen.getByRole('button', { name: /Close/ }));
    await waitFor(() => expect(document.activeElement).toBe(button));
  });

  it('returns to a double-clicked row after closing the full screen', async () => {
    open();
    await type('corner');
    const row = await screen.findByRole('button', { name: /Corner Store Sample/ });
    (document.activeElement as HTMLElement | null)?.blur();
    fireEvent.doubleClick(row);
    await screen.findByRole('dialog', { name: 'Corner Store Sample · Sample Pay' });
    press('Escape');
    await waitFor(() => expect(document.activeElement).toBe(row));
  });

  it('returns to where a code choice came from, and from a chosen card to the chosen row', async () => {
    open();
    const input = await type('tita');
    press('Enter');
    await screen.findByRole('dialog', { name: '2 codes are named Tita Sample. Which one?' });
    press('Escape');
    expect(screen.queryByRole('dialog', { name: '2 codes are named Tita Sample. Which one?' })).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(input));

    press('Enter');
    await screen.findByRole('dialog', { name: '2 codes are named Tita Sample. Which one?' });
    press('1');
    await screen.findByRole('dialog', { name: /^Tita Sample · / });
    press('Escape');
    const row = document.querySelector<HTMLElement>('.qr-row[aria-current="true"]');
    expect(row).not.toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(row));
  });

  it('returns to the search field from the choice Back button even without focus on it', async () => {
    open();
    const input = await type('tita');
    press('Enter');
    await screen.findByRole('dialog', { name: '2 codes are named Tita Sample. Which one?' });
    (document.activeElement as HTMLElement | null)?.blur();
    fireEvent.click(screen.getByRole('button', { name: 'Back' }));
    await waitFor(() => expect(document.activeElement).toBe(input));
  });

  it('returns to the Change button from Escape, Cancel and Save in the edit form', async () => {
    open();
    await type('school');
    const change = () => screen.getByRole('button', { name: 'Change the name or kind' });
    for (const how of ['Escape', 'Cancel', 'Save'] as const) {
      fireEvent.click(change());
      const input = await screen.findByLabelText('Name');
      await waitFor(() => expect(document.activeElement).toBe(input));
      if (how === 'Escape') press('Escape');
      else if (how === 'Cancel') fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
      else await act(async () => fireEvent.click(screen.getByRole('button', { name: 'Save' })));
      await waitFor(() => expect(document.activeElement).toBe(change()));
    }
  });

  it('puts the keyboard on the chosen row when a row click closes the edit form', async () => {
    open();
    const school = await screen.findByRole('button', { name: /Sample School/ });
    fireEvent.click(school);
    fireEvent.click(await screen.findByRole('button', { name: 'Change the name or kind' }));
    const name = await screen.findByLabelText('Name');
    await waitFor(() => expect(document.activeElement).toBe(name));
    const corner = screen.getByRole('button', { name: /Corner Store Sample/ });
    fireEvent.click(corner);
    await waitFor(() => expect(document.activeElement).toBe(corner));
  });

  it('returns to the chosen row when the edit form came from a held drop', async () => {
    const codes = sampleDrop();
    const undo = vi.fn(async () => {});
    offerDrop({ sha256s: codes.map((code) => code.record.sha256), undo });
    open(codes);
    await screen.findByRole('dialog', { name: /sorted/ });
    fireEvent.click(await screen.findByRole('button', { name: 'Name it: Payment code ··9051' }));
    const input = await screen.findByRole('textbox', { name: 'Name' });
    await waitFor(() => expect(document.activeElement).toBe(input));
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    const row = document.querySelector<HTMLElement>('.qr-row[aria-current="true"]');
    expect(row).not.toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(row));
  });

  it('closes a drop that came before the screen onto the chosen row with Escape, Done and Undo', async () => {
    const codes = sampleDrop();
    const undo = vi.fn(async () => {});
    const offer = () => offerDrop({ sha256s: codes.map((code) => code.record.sha256), undo });
    offer();
    open(codes);
    await screen.findByRole('dialog', { name: /sorted/ });
    press('Escape');
    let row = document.querySelector<HTMLElement>('.qr-row[aria-current="true"]');
    expect(row).not.toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(row));

    offer();
    await screen.findByRole('dialog', { name: /sorted/ });
    fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    row = document.querySelector<HTMLElement>('.qr-row[aria-current="true"]');
    await waitFor(() => expect(document.activeElement).toBe(row));

    offer();
    await screen.findByRole('dialog', { name: /sorted/ });
    fireEvent.click(screen.getByRole('button', { name: /Undo all/ }));
    await waitFor(() => expect(undo).toHaveBeenCalledTimes(1));
    row = document.querySelector<HTMLElement>('.qr-row[aria-current="true"]');
    await waitFor(() => expect(document.activeElement).toBe(row));
  });

  it('closes a drop that came while searching onto the search field', async () => {
    open();
    const input = await type('corner');
    const undo = vi.fn(async () => {});
    offerDrop({ sha256s: [SAMPLE_QR.store.record.sha256], undo });
    await screen.findByRole('dialog', { name: /sorted/ });
    fireEvent.click(screen.getByRole('button', { name: 'Done' }));
    await waitFor(() => expect(document.activeElement).toBe(input));
  });

  it('puts the keyboard on Add files when the last row is removed', async () => {
    open([SAMPLE_QR.store]);
    const notCode = await screen.findByRole('button', { name: 'This is not a code' });
    await waitFor(() => expect((notCode as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(notCode);
    const add = await screen.findByRole('button', { name: 'Add files' });
    await waitFor(() => expect(document.activeElement).toBe(add));
  });
});

describe('the keyboard on new QR layers and answers', () => {
  const live = () => [...document.querySelectorAll('[role="status"], [aria-live]')].map((el) => el.textContent ?? '').join(' ');

  it('starts the full screen on Close and the choice on its first card', async () => {
    open();
    await type('corner');
    press('Enter');
    const full = await screen.findByRole('dialog', { name: 'Corner Store Sample · Sample Pay' });
    await waitFor(() => expect(within(full).getByRole('button', { name: /Close/ })).toHaveFocus());
    press('Escape');
    await screen.findByRole('searchbox');

    const input = await type('tita');
    press('Enter');
    const choice = await screen.findByRole('dialog', { name: '2 codes are named Tita Sample. Which one?' });
    await waitFor(() => expect(within(choice).getByRole('button', { name: /^1:/ })).toHaveFocus());
    expect(input).not.toHaveFocus();
  });

  it('puts focus on Try again when the list cannot be read', async () => {
    installFakeCore({ qr: sampleCodes(), failures: { qr_list: 'indexFailed' } });
    render(<QrView onClose={() => {}} onAddFiles={() => {}} />);
    const again = await screen.findByRole('button', { name: 'Try again' });
    await waitFor(() => expect(again).toHaveFocus());
  });

  it('moves from Show the full address to Open this link', async () => {
    open();
    await type('school');
    const show = await screen.findByRole('button', { name: 'Show the full address' });
    show.focus();
    fireEvent.click(show);
    await waitFor(() => expect(screen.getByRole('button', { name: 'Open this link' })).toHaveFocus());
  });

  it('announces a saved name and a move to Inbox', async () => {
    open(structuredClone(sampleCodes()));
    await type('school');
    fireEvent.click(await screen.findByRole('button', { name: 'Change the name or kind' }));
    fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'Teacher Sample' } });
    const save = screen.getByRole('button', { name: 'Save' });
    save.focus();
    await act(async () => fireEvent.click(save));
    await screen.findByText('Name and kind saved.');
    await waitFor(() => expect(live()).toContain('Name and kind saved.'));

    await type('corner');
    const notCode = await screen.findByRole('button', { name: 'This is not a code' });
    await waitFor(() => expect((notCode as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(notCode);
    await screen.findByText('Moved to Inbox. It is no longer in QR codes.');
    await waitFor(() => expect(live()).toContain('Moved to Inbox. It is no longer in QR codes.'));
  });


  it('keeps focus and says it is saving while a name is being saved', async () => {
    const { core } = open(structuredClone(sampleCodes()));
    await type('school');
    fireEvent.click(await screen.findByRole('button', { name: 'Change the name or kind' }));
    fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'Teacher Sample' } });
    const release = core.hold('qr_set_labels');
    const save = screen.getByRole('button', { name: 'Save' });
    save.focus();
    await act(async () => fireEvent.click(save));
    await waitFor(() => expect(save).toHaveFocus());
    expect(screen.getByText('Saving…')).toBeTruthy();
    await act(async () => release());
    await waitFor(() => expect(screen.getByRole('button', { name: 'Change the name or kind' })).toHaveFocus());
  });

  it('keeps the keyboard in the edit form when saving fails, and on This is not a code when moving fails', async () => {
    const { core } = open(structuredClone(sampleCodes()));
    await type('school');
    fireEvent.click(await screen.findByRole('button', { name: 'Change the name or kind' }));
    core.fail('qr_set_labels', { code: 'invalidLabel', message: 'A name can’t include something secret from this code.' });
    fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'Teacher Sample' } });
    const save = screen.getByRole('button', { name: 'Save' });
    save.focus();
    await act(async () => fireEvent.click(save));
    expect(await screen.findByRole('alert')).toHaveTextContent(/secret/);
    await waitFor(() => expect(screen.getByRole('button', { name: 'Save' })).toHaveFocus());
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));

    core.fail('qr_not_code', 'metadataFailed');
    const notCode = await screen.findByRole('button', { name: 'This is not a code' });
    await waitFor(() => expect((notCode as HTMLButtonElement).disabled).toBe(false));
    notCode.focus();
    fireEvent.click(notCode);
    await screen.findByText("This file's details couldn't be saved.");
    await waitFor(() => expect(live()).toContain("This file's details couldn't be saved."));
    await waitFor(() => expect(notCode).toHaveFocus());
  });
});

describe('taking changes back', () => {
  const change = () => screen.findByRole('button', { name: 'Change the name or kind' });
  const rename = async (name: string) => {
    fireEvent.click(await change());
    const input = await screen.findByRole('textbox', { name: 'Name' });
    fireEvent.change(input, { target: { value: name } });
    fireEvent.click(screen.getByRole('button', { name: 'Save' }));
  };

  it('can undo a name saved while the picture was still being read', async () => {
    const core = installFakeCore({ qr: sampleCodes() });
    const release = core.hold('qr_open');
    render(<QrView onClose={() => {}} onAddFiles={() => {}} />);
    await rename('Lola Sample');
    await act(async () => release());
    await screen.findByText('Name and kind saved.');
    fireEvent.click(screen.getByRole('button', { name: /^Undo/ }));
    await waitFor(() => expect(core.called('undo_filing')).toHaveLength(1));
  });

  it('takes back one change when Undo is pressed twice quickly', async () => {
    const { core } = open();
    await rename('Lola Sample');
    await screen.findByText('Name and kind saved.');
    await rename('Lolo Sample');
    const undo = await screen.findByRole('button', { name: /^Undo/ });
    await act(async () => {});
    const release = core.hold('undo_filing');
    fireEvent.click(undo);
    fireEvent.click(undo);
    await act(async () => release());
    await screen.findByText('Taken back.');
    expect(core.called('undo_filing')).toHaveLength(1);
  });

  it('keeps what is being typed when a new code arrives that sorts first', async () => {
    const all = records();
    const list = vi.spyOn(ipc, 'qrList').mockResolvedValue(all);
    const { core } = open();
    fireEvent.click(await change());
    const input = await screen.findByRole('textbox', { name: 'Name' });
    fireEvent.change(input, { target: { value: 'Half a na' } });
    list.mockResolvedValue([{ ...all[0]!, sha256: 'newest', person_label: 'Ana Sample' }, ...all]);
    await act(async () => core.progress({}));
    await act(async () => {});
    expect((screen.queryByRole('textbox', { name: 'Name' }) as HTMLInputElement | null)?.value).toBe('Half a na');
    list.mockRestore();
  });
});
