import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { afterEach, expect, test } from 'vitest';
import { refusalCode } from './core';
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

test('the real core does not offer saving yet', () => {
  expect('savePdfs' in realCore()).toBe(false);
});
