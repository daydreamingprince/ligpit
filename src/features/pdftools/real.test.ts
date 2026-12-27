import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { afterEach, expect, test, vi } from 'vitest';
import { refusalCode, type NewFile } from './core';
import { realCore } from './real';

afterEach(clearMocks);

test('the real core asks the app commands for papers, pages and closing', async () => {
  const calls: { cmd: string; args: Record<string, unknown> }[] = [];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args: args as Record<string, unknown> });
    if (cmd === 'list_pdfs') return [{ id: '7', name: 'bill.pdf', folder: 'Bills/2026', pages: null, locked: false }];
    if (cmd === 'get_pdf_paper_states') return [{ id: '7', pages: 2, locked: false }];
    if (cmd === 'open_pdf') {
      const password = (args as { password?: string }).password;
      if (password === 'wrong') return Promise.reject({ code: 'wrongPassword', message: 'That password did not open it.' });
      return { pages: [{ paper: '7', index: 0, damaged: false }], losses: ['bookmarks'] };
    }
    if (cmd === 'get_pdf_page_image') return new Uint8Array([137, 80, 78, 71]).buffer;
    if (cmd === 'close_pdfs') return null;
  });
  const core = realCore();
  await expect(core.listPdfs()).resolves.toEqual([{ id: '7', name: 'bill.pdf', folder: 'Bills/2026', pages: null, locked: false }]);
  await expect(core.paperStates?.(['7'])).resolves.toEqual([{ id: '7', pages: 2, locked: false }]);
  await expect(core.openPdf('7')).resolves.toEqual({ pages: [{ paper: '7', index: 0, damaged: false }], losses: ['bookmarks'] });
  await expect(core.openPdf('7', 'plum')).resolves.toEqual({ pages: [{ paper: '7', index: 0, damaged: false }], losses: ['bookmarks'] });
  const error = await core.openPdf('7', 'wrong').catch((reason: unknown) => reason);
  expect(refusalCode(error, 'pdfUnreadable')).toBe('wrongPassword');
  const bytes = await core.pageImage({ paper: '7', index: 3, damaged: false }, 120);
  expect(new Uint8Array(bytes)).toEqual(new Uint8Array([137, 80, 78, 71]));
  await core.closePdfs?.(['7']);
  expect(calls).toEqual([
    { cmd: 'list_pdfs', args: {} },
    { cmd: 'get_pdf_paper_states', args: { ids: ['7'] } },
    { cmd: 'open_pdf', args: { id: '7' } },
    { cmd: 'open_pdf', args: { id: '7', password: 'plum' } },
    { cmd: 'open_pdf', args: { id: '7', password: 'wrong' } },
    { cmd: 'get_pdf_page_image', args: { id: '7', page: 3, maxPx: 120 } },
    { cmd: 'close_pdfs', args: { ids: ['7'] } },
  ]);
});

test('the real core saves, follows only its job, cancels on stop, and places or undoes a job', async () => {
  const calls: { cmd: string; args: Record<string, unknown> }[] = [];
  const pending = new Map<string, { resolve: (names: string[]) => void; reject: (error: unknown) => void }>();
  mockIPC((cmd, args) => {
    calls.push({ cmd, args: args as Record<string, unknown> });
    const jobId = (args as { jobId?: string }).jobId ?? '';
    if (cmd === 'save_pdfs') return new Promise<string[]>((resolve, reject) => { pending.set(jobId, { resolve, reject }); });
    if (cmd === 'place_pdf_save') return ['bill_copy.pdf'];
    if (cmd === 'cancel_pdf_job') return null;
    if (cmd === 'undo_pdf_save') return ['bill_copy.pdf'];
  }, { shouldMockEvents: true });
  const core = realCore();
  expect(core.savePdfs).toBeTypeOf('function');
  expect(core.placePdfSave).toBeTypeOf('function');
  expect(core.cancelPdfSave).toBeTypeOf('function');
  expect(core.undoPdfSave).toBeTypeOf('function');

  const files: NewFile[] = [{ name: 'bill_copy', folder: 'Bills/2026', pages: [{ paper: '7', index: 0, turn: 0 }] }];
  const progress = vi.fn();
  const saving = core.savePdfs!(files, { id: 'job-a', signal: new AbortController().signal, progress });
  await vi.waitFor(() => expect(calls.map((call) => call.cmd)).toContain('save_pdfs'));
  expect(calls.find((call) => call.cmd === 'save_pdfs')).toEqual({ cmd: 'save_pdfs', args: { files, jobId: 'job-a' } });
  await emit('pdf-save-progress', { jobId: 'other', done: 1, total: 2 });
  expect(progress).not.toHaveBeenCalled();
  await emit('pdf-save-progress', { jobId: 'job-a', done: 1, total: 2 });
  expect(progress).toHaveBeenCalledWith(1, 2);
  pending.get('job-a')!.resolve(['bill_copy.pdf']);
  await expect(saving).resolves.toEqual(['bill_copy.pdf']);
  await emit('pdf-save-progress', { jobId: 'job-a', done: 2, total: 2 });
  expect(progress).toHaveBeenCalledTimes(1);

  const stop = new AbortController();
  const cancelling = core.savePdfs!(files, { id: 'job-b', signal: stop.signal, progress: vi.fn() });
  await vi.waitFor(() => expect(pending.has('job-b')).toBe(true));
  stop.abort();
  await vi.waitFor(() => expect(calls).toContainEqual({ cmd: 'cancel_pdf_job', args: { jobId: 'job-b' } }));
  pending.get('job-b')!.reject({ code: 'cancelled' });
  const cancelled = await cancelling.catch((reason: unknown) => reason);
  expect(refusalCode(cancelled, 'saveFailed')).toBe('cancelled');

  const warned = core.savePdfs!(files, { id: 'job-c', signal: new AbortController().signal, progress: vi.fn() });
  await vi.waitFor(() => expect(pending.has('job-c')).toBe(true));
  pending.get('job-c')!.reject({ code: 'needsFontWarning' });
  const warning = await warned.catch((reason: unknown) => reason);
  expect(refusalCode(warning, 'saveFailed')).toBe('needsFontWarning');

  await expect(core.placePdfSave!('job-c')).resolves.toEqual(['bill_copy.pdf']);
  await core.cancelPdfSave!('job-a');
  await expect(core.undoPdfSave!('job-c')).resolves.toEqual(['bill_copy.pdf']);
  expect(calls).toContainEqual({ cmd: 'place_pdf_save', args: { jobId: 'job-c' } });
  expect(calls).toContainEqual({ cmd: 'cancel_pdf_job', args: { jobId: 'job-a' } });
  expect(calls).toContainEqual({ cmd: 'undo_pdf_save', args: { jobId: 'job-c' } });
});
