import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { FONT_WARNING_ADVICE, FONT_WARNING_TEXT, LOSSES, REFUSALS, refusalCode, type Loss, type PdfCore, type SavePdfs } from './core';
import { words } from '../remove/words';
import { PdfDesk } from './PdfDesk';

// Pages are not drawn here: the image never arrives.
const core = (
  savePdfs: SavePdfs,
  { folder = 'Bills/2026', losses = [] as Loss[], pages = 2, ...more }: { folder?: string; losses?: Loss[]; pages?: number } & Partial<PdfCore> = {},
): PdfCore => ({
  listPdfs: async () => [{ id: 'a', name: 'bill.pdf', folder, pages, locked: false }],
  openPdf: async () => ({ pages: Array.from({ length: pages }, (_, index) => ({ paper: 'a', index, damaged: false })), losses }),
  pageImage: () => new Promise<ArrayBuffer>(() => {}),
  closePdfs: async () => {},
  savePdfs,
  ...more,
});
const saved = async () => ['bill_copy.pdf'];
const refusing = (code: string) => async () => Promise.reject({ code });
const windows = () => vi.stubGlobal('navigator', { platform: 'Win32', userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64)' });
const mac = () => vi.stubGlobal('navigator', { platform: 'MacIntel', userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)' });

beforeEach(() => vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} }));
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });

const save = () => screen.findByRole('button', { name: 'Save as a new file' });

test('a save can be cancelled, and only one runs at a time', async () => {
  const savePdfs = vi.fn<SavePdfs>((_, job) => new Promise((_done, stop) => job!.signal.addEventListener('abort', () => stop({ code: 'cancelled' }))));
  render(<PdfDesk core={core(savePdfs)} start={['a']} />);
  const button = await save();
  fireEvent.click(button);
  fireEvent.click(button);
  expect(savePdfs).toHaveBeenCalledTimes(1);
  expect(screen.getByRole<HTMLButtonElement>('button', { name: /Turn left/ }).disabled).toBe(true);
  fireEvent.click(screen.getByRole('button', { name: /Cancel/ }));
  expect((await screen.findByRole('alert')).textContent).toBe(REFUSALS.cancelled);
  await save();
});

test('a full disk and an unknown failure say what happened', async () => {
  for (const [code, words] of [['diskFull', REFUSALS.diskFull], ['somethingElse', REFUSALS.saveFailed]] as const) {
    render(<PdfDesk core={core(refusing(code))} start={['a']} />);
    fireEvent.click(await save());
    expect((await screen.findByRole('alert')).textContent).toBe(words);
    cleanup();
  }
});

test('an unsafe removal and a missing page show their own words', async () => {
  expect(REFUSALS.cannotRemoveSafely).toBe('Ligpit cannot remove pages from this PDF safely. Nothing was saved. Your PDF has not changed.');
  expect(REFUSALS.pageOutOfRange).toBe("This page isn't in the file.");
  for (const [code, words] of [['cannotRemoveSafely', REFUSALS.cannotRemoveSafely], ['pageOutOfRange', REFUSALS.pageOutOfRange]] as const) {
    render(<PdfDesk core={core(refusing(code))} start={['a']} />);
    fireEvent.click(await save());
    expect((await screen.findByRole('alert')).textContent).toBe(words);
    cleanup();
  }
});

test('a file from the Inbox is said to be on the desk', async () => {
  render(<PdfDesk core={core(saved, { folder: 'Inbox' })} start={['a']} />);
  fireEvent.click(await save());
  expect(await screen.findByText('Saved the new file on your desk')).toBeTruthy();
  expect(within(screen.getByText('Saved the new file on your desk').parentElement!).queryByRole('button', { name: /Undo/ })).toBeNull();
});

test('a shared-font warning waits for Save anyway and places the same job', async () => {
  const jobIds: string[] = [];
  const savePdfs = vi.fn<SavePdfs>(async (_files, job) => {
    jobIds.push(job!.id);
    return Promise.reject({ code: 'needsFontWarning' });
  });
  let finish!: (names: string[]) => void;
  const placePdfSave = vi.fn((_jobId: string) => new Promise<string[]>((resolve) => { finish = resolve; }));
  const cancelPdfSave = vi.fn(async () => {});
  render(<PdfDesk core={core(savePdfs, { placePdfSave, cancelPdfSave })} start={['a']} />);
  fireEvent.click(await save());

  const card = await screen.findByRole('alert');
  expect(card.className).toBe('pdf-refused');
  expect(within(card).getByRole('heading', { name: 'Some letter shapes stay in the file.' })).toBeTruthy();
  expect(within(card).getByText(FONT_WARNING_TEXT)).toBeTruthy();
  expect(FONT_WARNING_TEXT).toBe('The pages you left out are not in the new file, but letter shapes they used may be. With special tools, someone could sometimes work out a short code or a name.');
  expect(within(card).getByText(FONT_WARNING_ADVICE).textContent).toBe('If that matters, do not share the new file.');
  expect(within(card).getByText('Your original has not changed.')).toBeTruthy();
  expect(within(card).getAllByRole('button').map((b) => [b.textContent, b.className])).toEqual([['Cancel', 'secondary'], ['Save anyway', 'secondary']]);
  expect(within(card).getByRole('button', { name: 'Save anyway' })).toBeTruthy();
  expect(within(card).getByRole('button', { name: 'Cancel' })).toBeTruthy();
  await waitFor(() => expect(card).toHaveFocus());
  expect(jobIds).toHaveLength(1);
  expect(jobIds[0]).toBeTruthy();
  expect(placePdfSave).not.toHaveBeenCalled();

  fireEvent.click(within(card).getByRole('button', { name: 'Save anyway' }));
  expect(placePdfSave).toHaveBeenCalledWith(jobIds[0]);
  expect(await screen.findByText('Checking the new file…')).toBeTruthy();
  await act(async () => finish(['bill_copy.pdf']));
  expect(await screen.findByText('Saved the new file in Bills/2026')).toBeTruthy();
  expect(cancelPdfSave).not.toHaveBeenCalled();
});

test('cancelling a shared-font warning drops the job and saves nothing', async () => {
  const savePdfs = vi.fn<SavePdfs>(async () => Promise.reject({ code: 'needsFontWarning' }));
  const cancelPdfSave = vi.fn(async () => {});
  const placePdfSave = vi.fn(async () => ['bill_copy.pdf']);
  render(<PdfDesk core={core(savePdfs, { placePdfSave, cancelPdfSave })} start={['a']} />);
  fireEvent.click(await save());
  const card = await screen.findByRole('alert');
  expect(within(card).getByRole('button', { name: 'Cancel' })).toBeTruthy();
  fireEvent.click(within(card).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(cancelPdfSave).toHaveBeenCalledWith(savePdfs.mock.calls[0]![1]!.id));
  await waitFor(() => expect(screen.getByRole('alert').textContent).toBe(REFUSALS.cancelled));
  expect(placePdfSave).not.toHaveBeenCalled();
  expect(screen.getByRole('button', { name: 'Save as a new file' })).toBeTruthy();
  expect(screen.queryByText('Saved the new file in Bills/2026')).toBeNull();
});

test('Escape cancels a shared-font warning', async () => {
  const savePdfs = vi.fn<SavePdfs>(async () => Promise.reject({ code: 'needsFontWarning' }));
  const cancelPdfSave = vi.fn(async () => {});
  render(<PdfDesk core={core(savePdfs, { cancelPdfSave, placePdfSave: vi.fn(async () => ['bill_copy.pdf']) })} start={['a']} />);
  fireEvent.click(await save());
  const card = await screen.findByRole('alert');
  fireEvent.keyDown(card, { key: 'Escape' });
  await waitFor(() => expect(cancelPdfSave).toHaveBeenCalledWith(savePdfs.mock.calls[0]![1]!.id));
  await waitFor(() => expect(screen.getByRole('alert').textContent).toBe(REFUSALS.cancelled));
  expect(screen.getByRole('button', { name: 'Save as a new file' })).toBeTruthy();
});

test('closing the screen while a shared-font warning waits cancels the kept job once', async () => {
  const savePdfs = vi.fn<SavePdfs>(async () => Promise.reject({ code: 'needsFontWarning' }));
  const cancelPdfSave = vi.fn(async () => {});
  const placePdfSave = vi.fn(async () => ['bill_copy.pdf']);
  const view = render(<PdfDesk core={core(savePdfs, { cancelPdfSave, placePdfSave })} start={['a']} />);
  fireEvent.click(await save());
  await screen.findByRole('alert');
  const jobId = savePdfs.mock.calls[0]![1]!.id;
  expect(cancelPdfSave).not.toHaveBeenCalled();
  view.unmount();
  expect(cancelPdfSave).toHaveBeenCalledWith(jobId);
  await act(async () => { await new Promise((done) => setTimeout(done, 10)); });
  expect(cancelPdfSave).toHaveBeenCalledTimes(1);
  expect(placePdfSave).not.toHaveBeenCalled();
});

test('leaving after cancelling a shared-font warning does not cancel its job again', async () => {
  const savePdfs = vi.fn<SavePdfs>(async () => Promise.reject({ code: 'needsFontWarning' }));
  const cancelPdfSave = vi.fn(async () => {});
  const view = render(<PdfDesk core={core(savePdfs, { cancelPdfSave, placePdfSave: vi.fn(async () => ['bill_copy.pdf']) })} start={['a']} />);
  fireEvent.click(await save());
  const card = await screen.findByRole('alert');
  fireEvent.click(within(card).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(cancelPdfSave).toHaveBeenCalledTimes(1));
  view.unmount();
  await act(async () => { await new Promise((done) => setTimeout(done, 10)); });
  expect(cancelPdfSave).toHaveBeenCalledTimes(1);
});

test('Undo takes a saved file back and returns to the form with a notice', async () => {
  let jobId = '';
  const savePdfs = vi.fn<SavePdfs>(async (_files, job) => {
    jobId = job!.id;
    return ['bill_copy.pdf'];
  });
  const undoPdfSave = vi.fn(async () => ['bill_copy.pdf']);
  render(<PdfDesk core={core(savePdfs, { undoPdfSave })} start={['a']} />);
  fireEvent.click(await save());
  await screen.findByText('Saved the new file in Bills/2026');
  const done = document.querySelector<HTMLElement>('.pdf-done')!;
  fireEvent.click(within(done).getByRole('button', { name: 'Undo' }));
  expect(undoPdfSave).toHaveBeenCalledWith(jobId);
  expect(await screen.findByText('Undone. 1 new file is no longer in your folder.')).toBeTruthy();
  await waitFor(() => expect(screen.queryByText('Saved the new file in Bills/2026')).toBeNull());
  expect(screen.getByRole('button', { name: 'Save as a new file' })).toBeTruthy();
});

test('each Undo refusal shows the sentence for what went wrong and keeps it saved', async () => {
  windows();
  expect(REFUSALS.undoUnavailable).toBe("Couldn't undo. The file has since moved or changed, so it stays where it is.");
  const cases = [
    ['undoUnavailable', "Couldn't undo. The file has since moved or changed, so it stays where it is."],
    ['noTrash', 'This file can’t go to the Recycle Bin, so nothing was removed. The file is where it was.'],
    ['fileInUse', 'This file is open in another app. Close it and try again.'],
    ['inUse', 'This file is open in another app. Close it and try again.'],
    ['moveFailed', 'Ligpit couldn’t remove this. Your file is unchanged.'],
    ['noVault', 'Choose a folder for your Vault first.'],
    ['vaultMissing', "This Vault folder isn't available. Reconnect the drive or choose another folder."],
    ['vaultUnavailable', "This Vault couldn't be opened. Choose another folder."],
    ['vaultChanged', 'The Vault changed. Try again.'],
    ['settingsUnreadable', "Settings couldn't be read. Choose a folder for your Vault."],
    ['indexFailed', "Ligpit couldn't update its list of your papers. Your files are safe in your folder."],
    ['readingFailed', "Text reading couldn't start."],
    ['internal', 'Something went wrong. Try again.'],
  ] as const;
  for (const [code, sentence] of cases) {
    render(<PdfDesk core={core(async () => ['bill_copy.pdf'], { undoPdfSave: refusing(code) })} start={['a']} />);
    fireEvent.click(await save());
    await screen.findByText('Saved the new file in Bills/2026');
    const done = document.querySelector<HTMLElement>('.pdf-done')!;
    fireEvent.click(within(done).getByRole('button', { name: 'Undo' }));
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe(sentence));
    expect(screen.getByText('Saved the new file in Bills/2026')).toBeTruthy();
    cleanup();
  }
});

test('Undo says Recycle Bin on Windows and Trash on a Mac', async () => {
  for (const [computer, bin] of [[windows, 'Recycle Bin'], [mac, 'Trash']] as const) {
    computer();
    expect(REFUSALS.undoPartial).toBe(`Some new files were moved to the ${bin}, but not all. Try Undo again for the rest.`);
    expect(REFUSALS.noTrash).toBe(words.noBin());
    const partial = await (async () => {
      let calls = 0;
      const undoPdfSave = vi.fn(async () => {
        calls += 1;
        if (calls === 1) throw { code: 'undoPartial' };
        return ['bill_copy.pdf'];
      });
      render(<PdfDesk core={core(async () => ['bill_copy.pdf'], { undoPdfSave })} start={['a']} />);
      fireEvent.click(await save());
      await screen.findByText('Saved the new file in Bills/2026');
      const done = document.querySelector<HTMLElement>('.pdf-done')!;
      fireEvent.click(within(done).getByRole('button', { name: 'Undo' }));
      await waitFor(() => expect(screen.getByRole('alert').textContent).toBe(`Some new files were moved to the ${bin}, but not all. Try Undo again for the rest.`));
      expect(screen.getByText('Saved the new file in Bills/2026')).toBeTruthy();
      fireEvent.click(within(done).getByRole('button', { name: 'Undo' }));
      expect(await screen.findByText('Undone. 1 new file is no longer in your folder.')).toBeTruthy();
      expect(undoPdfSave).toHaveBeenCalledTimes(2);
      return screen.getByText('Undone. 1 new file is no longer in your folder.').textContent;
    })();
    expect(partial).not.toContain('Trash');
    expect(partial).not.toContain('Recycle Bin');
    cleanup();

    render(<PdfDesk core={core(async () => ['bill_copy.pdf'], { undoPdfSave: refusing('noTrash') })} start={['a']} />);
    fireEvent.click(await save());
    await screen.findByText('Saved the new file in Bills/2026');
    const done = document.querySelector<HTMLElement>('.pdf-done')!;
    fireEvent.click(within(done).getByRole('button', { name: 'Undo' }));
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe(`This file can’t go to the ${bin}, so nothing was removed. The file is where it was.`));
    cleanup();
  }
});

test('a finished Undo after a partial one gives the true number of files', async () => {
  windows();
  const savePdfs = vi.fn<SavePdfs>(async () => ['bill_part-1.pdf', 'bill_part-2.pdf']);
  let calls = 0;
  const undoPdfSave = vi.fn(async () => {
    calls += 1;
    if (calls === 1) throw { code: 'undoPartial' };
    return ['bill_part-2.pdf'];
  });
  render(<PdfDesk core={core(savePdfs, { undoPdfSave, pages: 2 })} start={['a']} />);
  fireEvent.click(await screen.findByRole('button', { name: /Page 2 of 2/ }));
  fireEvent.click(screen.getByRole('button', { name: /Split here/ }));
  fireEvent.click(await screen.findByRole('button', { name: 'Save 2 new files' }));
  await screen.findByText('Saved 2 new files in Bills/2026');
  const done = document.querySelector<HTMLElement>('.pdf-done')!;
  fireEvent.click(within(done).getByRole('button', { name: 'Undo' }));
  await waitFor(() => expect(screen.getByRole('alert').textContent).toBe(REFUSALS.undoPartial));
  expect(screen.getByText('Saved 2 new files in Bills/2026')).toBeTruthy();
  fireEvent.click(within(done).getByRole('button', { name: 'Undo' }));
  expect(await screen.findByText('Undone. 2 new files are no longer in your folder.')).toBeTruthy();
  expect(undoPdfSave).toHaveBeenCalledTimes(2);
});

test('only what the file really has is listed as lost', async () => {
  render(<PdfDesk core={core(saved, { losses: ['bookmarks', 'notes'] })} start={['a']} />);
  await save();
  const items = screen.getByRole('heading', { name: 'What the new file will not have' }).parentElement!.querySelectorAll('li');
  expect([...items].map((li) => li.textContent)).toEqual([LOSSES.notes, LOSSES.bookmarks]);
});

test('a paper with nothing to lose is shown no list', async () => {
  render(<PdfDesk core={core(saved)} start={['a']} />);
  await save();
  expect(screen.queryByText(/will not have/)).toBeNull();
});

test('a refused removal says what to do, and putting the pages together clears it', async () => {
  render(<PdfDesk core={core(refusing('removedContentRemains'), { pages: 3 })} start={['a']} />);
  await save();
  fireEvent.click(screen.getByRole('button', { name: /^Remove Del/ }));
  fireEvent.click(await save());
  const alert = await screen.findByRole('alert');
  expect(alert.textContent).toContain('Your original has not changed.');
  expect(alert.textContent).not.toMatch(/safe|secure/i);
  fireEvent.click(screen.getByRole('button', { name: 'Put the pages back together' }));
  expect(screen.queryByRole('alert')).toBeNull();
  expect(screen.getByRole('button', { name: /Page 3 of 3/ })).toBeTruthy();
});

test('a moved file sends the person back to choose again', async () => {
  render(<PdfDesk core={core(refusing('fileMoved'))} start={['a']} />);
  fireEvent.click(await save());
  fireEvent.click(await screen.findByRole('button', { name: 'Choose the papers again' }));
  expect(await screen.findByRole('heading', { name: 'Which papers?' })).toBeTruthy();
});

test('a paper that cannot be opened says why on the choosing screen', async () => {
  render(<PdfDesk core={{ ...core(saved), openPdf: async () => Promise.reject({ code: 'pdfUnreadable' }) }} />);
  fireEvent.click(await screen.findByRole('button', { name: /bill/ }));
  fireEvent.click(screen.getByRole('button', { name: 'Lay out the pages' }));
  expect((await screen.findByRole('alert')).textContent).toBe(REFUSALS.pdfUnreadable);
  expect(screen.getByText('Damaged')).toBeTruthy();
  expect(screen.getByText('Cannot be opened')).toBeTruthy();
});

test('a PDF not opened just now is not called damaged and can be chosen again', async () => {
  const exact = 'Ligpit could not open this PDF just now. Try again. The file has not changed.';
  let attempts = 0;
  const openPdf = vi.fn(async (id: string) => {
    attempts += 1;
    if (attempts === 1) throw { code: 'pdfNotOpened' };
    return {
      pages: [{ paper: id, index: 0, damaged: false }, { paper: id, index: 1, damaged: false }],
      losses: [],
    };
  });
  render(<PdfDesk core={{ ...core(saved), openPdf }} />);
  const paper = await screen.findByRole('button', { name: /bill/ });
  fireEvent.click(paper);
  fireEvent.click(screen.getByRole('button', { name: 'Lay out the pages' }));
  const alert = await screen.findByRole('alert');
  expect(REFUSALS.pdfNotOpened).toBe(exact);
  expect(alert.textContent).toBe(exact);
  expect(screen.queryByText('Damaged')).toBeNull();
  expect(screen.queryByText('Cannot be opened')).toBeNull();
  const again = screen.getByRole('button', { name: /bill/ });
  expect(again.getAttribute('aria-pressed')).toBe('false');
  expect((again as HTMLButtonElement).disabled).toBe(false);
  fireEvent.click(again);
  expect(screen.queryByRole('alert')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Lay out the pages' }));
  expect(await screen.findByRole('button', { name: 'Save as a new file' })).toBeTruthy();
  expect(openPdf).toHaveBeenCalledTimes(2);
});

test('a PDF that is too big, too long or one of too many open says its own sentence', async () => {
  const refusals = [
    ['pdfTooLarge', 'This PDF is bigger than 128 MB, so it cannot be opened here. The file has not changed.'],
    ['pdfTooManyPages', 'This PDF has more than 5,000 pages, so it cannot be opened here. The file has not changed.'],
    ['tooManyPdfsOpen', 'Too many PDFs are open here. Go back, choose fewer, and try again.'],
  ] as const;
  for (const [code, sentence] of refusals) {
    expect(REFUSALS[code]).toBe(sentence);
    render(<PdfDesk core={{ ...core(saved), openPdf: async () => Promise.reject({ code }) }} />);
    fireEvent.click(await screen.findByRole('button', { name: /bill/ }));
    fireEvent.click(screen.getByRole('button', { name: 'Lay out the pages' }));
    expect((await screen.findByRole('alert')).textContent).toBe(sentence);
    cleanup();
  }
});

test('going back from too many open PDFs closes them and lets a smaller choice open', async () => {
  const opened = new Set<string>();
  const papers = [
    { id: 'a', name: 'first.pdf', folder: 'Bills/2026', pages: 1, locked: false },
    { id: 'b', name: 'second.pdf', folder: 'Bills/2026', pages: 1, locked: false },
  ];
  const closePdfs = vi.fn(async (ids: string[]) => {
    for (const id of ids) opened.delete(id);
  });
  const openPdf = vi.fn(async (id: string) => {
    if (opened.size >= 1) throw { code: 'tooManyPdfsOpen' };
    opened.add(id);
    return { pages: [{ paper: id, index: 0, damaged: false }], losses: [] };
  });
  const pdfCore: PdfCore = {
    listPdfs: async () => papers,
    openPdf,
    pageImage: () => new Promise<ArrayBuffer>(() => {}),
    closePdfs,
    savePdfs: saved,
  };
  function Host() {
    const [here, setHere] = useState(false);
    return here
      ? <PdfDesk core={pdfCore} onExit={() => setHere(false)} />
      : <button type="button" onClick={() => setHere(true)}>PDF pages</button>;
  }
  render(<Host />);
  fireEvent.click(screen.getByRole('button', { name: 'PDF pages' }));
  fireEvent.click(await screen.findByRole('button', { name: /first/ }));
  fireEvent.click(screen.getByRole('button', { name: /second/ }));
  fireEvent.click(screen.getByRole('button', { name: 'Lay out the pages' }));
  expect((await screen.findByRole('alert')).textContent).toBe(REFUSALS.tooManyPdfsOpen);
  expect(opened.size).toBe(1);
  fireEvent.click(screen.getByRole('button', { name: /Back to desk/ }));
  expect(await screen.findByRole('button', { name: 'PDF pages' })).toBeTruthy();
  await waitFor(() => expect(closePdfs).toHaveBeenCalledWith(['a']));
  expect(opened.size).toBe(0);
  fireEvent.click(screen.getByRole('button', { name: 'PDF pages' }));
  fireEvent.click(await screen.findByRole('button', { name: /second/ }));
  fireEvent.click(screen.getByRole('button', { name: 'Lay out the pages' }));
  expect(await screen.findByRole('button', { name: /Turn left/ })).toBeTruthy();
  expect(opened.has('b')).toBe(true);
});

test('2,000 pages draw only the first screenful, and End reaches the last', async () => {
  render(<PdfDesk core={core(saved, { pages: 2000 })} start={['a']} />);
  await save();
  expect(document.querySelectorAll('[data-at]').length).toBeLessThan(100);
  const first = document.querySelector<HTMLElement>('[data-at="0"]')!;
  fireEvent.keyDown(first, { key: 'End' });
  expect(await screen.findByText('Page 2,000', { selector: 'strong' })).toBeTruthy();
});

test('a core that cannot save offers no save button', async () => {
  const { savePdfs: _save, ...read } = core(saved);
  render(<PdfDesk core={read} start={['a']} />);
  await screen.findByRole('button', { name: /Turn left/ });
  expect(screen.queryByRole('button', { name: /Save/ })).toBeNull();
});

test('opened papers are closed when the papers are chosen again and when the screen closes', async () => {
  const closePdfs = vi.fn(async () => {});
  const savePdfs = vi.fn<SavePdfs>(async () => Promise.reject({ code: 'fileMoved' }));
  const view = render(<PdfDesk core={{ ...core(savePdfs), closePdfs }} start={['a']} />);
  fireEvent.click(await save());
  fireEvent.click(await screen.findByRole('button', { name: 'Choose the papers again' }));
  expect(await screen.findByRole('heading', { name: 'Which papers?' })).toBeTruthy();
  expect(closePdfs).toHaveBeenCalledWith(['a']);

  closePdfs.mockClear();
  fireEvent.click(await screen.findByRole('button', { name: /bill/ }));
  fireEvent.click(screen.getByRole('button', { name: 'Lay out the pages' }));
  await screen.findByRole('button', { name: /Turn left/ });
  fireEvent.click(screen.getByRole('button', { name: 'Choose other papers' }));
  expect(closePdfs).toHaveBeenCalledWith(['a']);

  closePdfs.mockClear();
  fireEvent.click(screen.getByRole('button', { name: 'Lay out the pages' }));
  await screen.findByRole('button', { name: /Turn left/ });
  view.unmount();
  expect(closePdfs).toHaveBeenCalledWith(['a']);
});

test('the choosing screen does not ask for page pictures before a paper is open', async () => {
  const pageImage = vi.fn(async () => new ArrayBuffer(0));
  const base = core(saved);
  render(<PdfDesk core={{ ...base, pageImage }} />);
  await screen.findByRole('button', { name: /bill/ });
  expect(document.querySelector('.pdf-papers canvas')).toBeNull();
  expect(pageImage).not.toHaveBeenCalled();
});


test('page counts come for visible rows only, in small groups, and stop when the screen closes', async () => {
  const observers: { callback: IntersectionObserverCallback; targets: Element[] }[] = [];
  vi.stubGlobal('IntersectionObserver', class {
    targets: Element[] = [];
    constructor(callback: IntersectionObserverCallback) { observers.push({ callback, targets: this.targets }); }
    observe(el: Element) { this.targets.push(el); }
    disconnect() {}
  });
  const listPdfs = async () => Array.from({ length: 30 }, (_, i) => ({ id: String(i), name: `paper-${i}.pdf`, folder: 'Inbox', pages: null, locked: false }));
  let release!: (value: { id: string; pages: number | null; locked: boolean }[]) => void;
  const paperStates = vi.fn((_ids: string[]) => new Promise<{ id: string; pages: number | null; locked: boolean }[]>((done) => { release = done; }));
  const view = render(<PdfDesk core={{ ...core(saved), listPdfs, paperStates }} />);
  await screen.findByRole('button', { name: /paper-0/ });
  const row = screen.getByRole('button', { name: /paper-0/ });
  expect(row.querySelector('.pdf-note')?.textContent).toBe('');
  await waitFor(() => expect(observers.length).toBeGreaterThan(0));
  const all = observers.at(-1)!.targets;
  act(() => observers.at(-1)!.callback(all.map((target) => ({ target, isIntersecting: true } as IntersectionObserverEntry)), null as unknown as IntersectionObserver));
  await waitFor(() => expect(paperStates).toHaveBeenCalledTimes(1));
  const first = paperStates.mock.calls[0]![0];
  expect(first.length).toBeLessThanOrEqual(8);
  expect(first[0]).toBe('0');
  await act(async () => release(first.map((id, i) => ({ id, pages: i === 0 ? 3 : null, locked: i === 1 }))));
  await waitFor(() => expect(paperStates.mock.calls.length).toBeGreaterThan(1));
  expect(paperStates.mock.calls[1]![0]).not.toContain(first[0]);
  expect(await screen.findByText('3 pages')).toBeTruthy();
  view.unmount();
  const called = paperStates.mock.calls.length;
  await act(async () => release([]));
  expect(paperStates.mock.calls.length).toBe(called);
});

test('unknown codes are read as the fallback', () => {
  expect(refusalCode(new Error('no'), 'saveFailed')).toBe('saveFailed');
  expect(refusalCode({ code: 'toString' }, 'saveFailed')).toBe('saveFailed');
});
