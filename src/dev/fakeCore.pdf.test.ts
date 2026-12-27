// The pretend core's PDF commands, as the real core's commands behave.
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { closePdfs, getPdfPageImage, getPdfPaperStates, listPdfs, openPdf } from '../lib/ipc';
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
