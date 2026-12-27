// The pretend core's PDF commands, as the real core's commands behave.
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cancelPdfJob, closePdfs, getPdfPageImage, getPdfPaperStates, listPdfs, onPdfSaveProgress, openPdf, placePdfSave, savePdfs, undoPdfSave } from '../lib/ipc';
import { FAILURE_MESSAGES, installFakeCore } from './fakeCore';
import { fake, type FakePaper } from './papers';

afterEach(clearMocks);

describe('fake core PDF commands', () => {
  it('lists PDF rows from the index, then page counts and locked state for shown rows', async () => {
    installFakeCore({
      inbox: [fake(1, 'warranty'), fake(2, 'receipt'), fake(3, 'locked')],
      shelves: [[0, null], [1, '2026-11-02_Juniper-Home_kettle-warranty.pdf'], [0, null], [0, null], [0, null], [0, null]],
      pageCount: 3,
    });
    const papers = await listPdfs();
    expect(papers.map((p) => p.id)).toEqual(['1', '3', '20000']);
    expect(papers[0]).toEqual({ id: '1', name: 'IMG_4801.pdf', folder: 'Inbox', pages: null, locked: false });
    expect(papers[1]).toMatchObject({ id: '3', folder: 'Inbox', pages: null, locked: false });
    expect(papers[1]!.name).toMatch(/\.pdf$/);
    expect(papers[2]).toMatchObject({ id: '20000', folder: 'Warranties/2026', pages: null, locked: false });
    expect(papers[2]!.name).toMatch(/\.pdf$/);

    const states = await getPdfPaperStates(['1', '3', '20000']);
    expect(states).toEqual([
      { id: '1', pages: 3, locked: false },
      { id: '3', pages: null, locked: true },
      { id: '20000', pages: 3, locked: false },
    ]);
  });

  it('opens, renders, locks and closes PDFs by string id, never keeping a password', async () => {
    const pageImage = vi.fn(async (_paper: FakePaper, _maxPx: number) => new Uint8Array([137, 80, 78, 71]).buffer);
    const core = installFakeCore({
      inbox: [fake(1, 'warranty'), fake(3, 'locked')],
      pageCount: 2,
      pageImage,
    });

    await expect(openPdf('1')).resolves.toEqual({
      pages: [{ paper: '1', index: 0, damaged: false }, { paper: '1', index: 1, damaged: false }],
      losses: [],
    });
    await expect(openPdf('3')).rejects.toMatchObject({ code: 'wrongPassword', message: FAILURE_MESSAGES.wrongPassword });
    await expect(openPdf('3', 'nope')).rejects.toMatchObject({ code: 'wrongPassword' });
    const locked = await openPdf('3', 'plum');
    expect(locked.pages).toHaveLength(2);
    expect(locked.losses).toEqual(['password']);

    const bytes = await getPdfPageImage('1', 1, 9000);
    expect(new Uint8Array(bytes)).toEqual(new Uint8Array([137, 80, 78, 71]));
    expect(pageImage).toHaveBeenCalledTimes(1);
    expect(pageImage.mock.calls[0]![1]).toBe(3500);
    expect(core.called('get_pdf_page_image')).toEqual([{ id: '1', page: 1, maxPx: 9000 }]);

    await expect(getPdfPageImage('1', 2, 200)).rejects.toMatchObject({ code: 'pageOutOfRange' });
    await expect(getPdfPageImage('1', 0, 0)).rejects.toMatchObject({ code: 'invalidSize' });
    await expect(getPdfPageImage('abc', 0, 200)).rejects.toMatchObject({ code: 'notFound' });
    await expect(getPdfPageImage('99', 0, 200)).rejects.toMatchObject({ code: 'notFound' });

    await closePdfs(['1', '3']);
    expect(core.called('close_pdfs')).toEqual([{ ids: ['1', '3'] }]);
    await expect(getPdfPageImage('1', 0, 200)).rejects.toMatchObject({ code: 'notFound' });
    await expect(getPdfPageImage('3', 0, 200)).rejects.toMatchObject({ code: 'notFound' });
  });

  it('refuses a moved or missing paper, a non-PDF and a changed row', async () => {
    installFakeCore({
      inbox: [fake(1, 'warranty'), fake(2, 'receipt')],
      pageImage: async () => new Uint8Array([137, 80, 78, 71]).buffer,
    });
    await expect(openPdf('abc')).rejects.toMatchObject({ code: 'fileMoved', message: FAILURE_MESSAGES.fileMoved });
    await expect(openPdf('99')).rejects.toMatchObject({ code: 'fileMoved' });
    await expect(openPdf('2')).rejects.toMatchObject({ code: 'pdfUnreadable', message: FAILURE_MESSAGES.pdfUnreadable });
  });
});

describe('fake core PDF saving', () => {
  const pages = (count: number) => Array.from({ length: count }, (_, index) => ({ paper: '1', index, turn: 0 as const }));
  const file = (name: string, folder = 'Inbox', count = 2) => ({ name, folder, pages: pages(count) });

  it('saves, reports copied pages, numbers a taken name, and undoes one job', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'warranty')], pageCount: 2 });
    const events: { jobId: string; done: number; total: number }[] = [];
    const unlisten = await onPdfSaveProgress((progress) => events.push(progress));
    await expect(savePdfs([file('bill copy')], 'job-a')).resolves.toEqual(['bill copy.pdf']);
    expect(events).toEqual([
      { jobId: 'job-a', done: 0, total: 2 },
      { jobId: 'job-a', done: 1, total: 2 },
      { jobId: 'job-a', done: 2, total: 2 },
    ]);
    await expect(savePdfs([file('bill copy'), file('bill copy', 'Bills/2026', 1)], 'job-b')).resolves.toEqual(['bill copy (2).pdf', 'bill copy.pdf']);
    await expect(undoPdfSave('job-a')).resolves.toEqual(['bill copy.pdf']);
    await expect(undoPdfSave('job-a')).rejects.toMatchObject({ code: 'undoUnavailable', message: FAILURE_MESSAGES.undoUnavailable });
    await expect(savePdfs([file('bill copy')], 'job-c')).resolves.toEqual(['bill copy.pdf']);
    await expect(undoPdfSave('job-b')).resolves.toEqual(['bill copy (2).pdf', 'bill copy.pdf']);
    unlisten();
    expect(core.called('save_pdfs')).toHaveLength(3);
    expect(core.called('undo_pdf_save')).toHaveLength(3);
  });

  it('keeps a shared-font warning aside until Save anyway or Cancel', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'warranty')], pageCount: 2, pdfSaveWarning: true });
    await expect(savePdfs([file('shared')], 'warn-a')).rejects.toMatchObject({ code: 'needsFontWarning', message: FAILURE_MESSAGES.needsFontWarning });
    await expect(undoPdfSave('warn-a')).rejects.toMatchObject({ code: 'undoUnavailable' });
    await expect(placePdfSave('warn-a')).resolves.toEqual(['shared.pdf']);
    await expect(undoPdfSave('warn-a')).resolves.toEqual(['shared.pdf']);

    await expect(savePdfs([file('shared')], 'warn-b')).rejects.toMatchObject({ code: 'needsFontWarning' });
    await cancelPdfJob('warn-b');
    await expect(placePdfSave('warn-b')).rejects.toMatchObject({ code: 'cancelled', message: FAILURE_MESSAGES.cancelled });
    await expect(undoPdfSave('warn-b')).rejects.toMatchObject({ code: 'undoUnavailable' });
    await expect(placePdfSave('missing')).rejects.toMatchObject({ code: 'saveFailed', message: FAILURE_MESSAGES.saveFailed });
    expect(core.called('cancel_pdf_job')).toEqual([{ jobId: 'warn-b' }]);
  });

  it('cancels a slow save after a copied page and leaves nothing to undo', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'warranty')], pageCount: 3, pdfSaveDelayMs: 60 });
    const events: string[] = [];
    let sawPage!: () => void;
    const firstPage = new Promise<void>((resolve) => { sawPage = resolve; });
    const unlisten = await onPdfSaveProgress((progress) => {
      events.push(`${progress.jobId}:${progress.done}/${progress.total}`);
      if (progress.jobId === 'slow' && progress.done > 0) sawPage();
    });
    const saving = savePdfs([file('slow copy', 'Inbox', 3)], 'slow');
    await firstPage;
    await cancelPdfJob('slow');
    await expect(saving).rejects.toMatchObject({ code: 'cancelled', message: FAILURE_MESSAGES.cancelled });
    unlisten();
    expect(events.slice(0, 2)).toEqual(['slow:0/3', 'slow:1/3']);
    await expect(undoPdfSave('slow')).rejects.toMatchObject({ code: 'undoUnavailable' });
    expect(core.called('cancel_pdf_job')).toEqual([{ jobId: 'slow' }]);
  });

  it('reports save and Undo refusals with their own words, including no Trash', async () => {
    const core = installFakeCore({ inbox: [fake(1, 'warranty')], pageCount: 2 });
    core.fail('save_pdfs', 'diskFull');
    await expect(savePdfs([file('copy')], 'full')).rejects.toMatchObject({ code: 'diskFull', message: FAILURE_MESSAGES.diskFull });
    core.fail('save_pdfs', 'removedContentRemains');
    await expect(savePdfs([file('copy')], 'leak')).rejects.toMatchObject({ code: 'removedContentRemains', message: FAILURE_MESSAGES.removedContentRemains });
    core.fail('save_pdfs', null);
    await expect(savePdfs([file('copy')], 'ok')).resolves.toEqual(['copy.pdf']);
    core.fail('undo_pdf_save', 'undoUnavailable');
    await expect(undoPdfSave('ok')).rejects.toMatchObject({ code: 'undoUnavailable', message: FAILURE_MESSAGES.undoUnavailable });
    core.fail('undo_pdf_save', null);
    await expect(undoPdfSave('ok')).resolves.toEqual(['copy.pdf']);

    const noTrash = installFakeCore({ inbox: [fake(1, 'warranty')], pageCount: 2, noTrash: true });
    await expect(savePdfs([file('kept')], 'kept')).resolves.toEqual(['kept.pdf']);
    await expect(undoPdfSave('kept')).rejects.toMatchObject({ code: 'noTrash', message: FAILURE_MESSAGES.noTrash });
    expect(await savePdfs([file('kept')], 'kept-too')).toEqual(['kept (2).pdf']);
    expect(noTrash.called('save_pdfs')).toHaveLength(2);
  });
});
