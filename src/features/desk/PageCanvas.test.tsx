import { cleanup, render, screen } from '@testing-library/react';
import { clearMocks } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { installFakeCore } from '../../dev/fakeCore';
import { fake } from '../../dev/papers';
import { PageCanvas } from './PageCanvas';
import { forgetPages, loadPage, pageKey } from './pageImages';

afterEach(() => {
  cleanup();
  clearMocks();
  forgetPages();
  vi.unstubAllGlobals();
});

const NO_PDF = 'This copy of Ligpit can’t open PDFs.';

describe('PageCanvas', () => {
  it('says this copy cannot open PDFs when PDFium fails, in the page and its name', async () => {
    const paper = fake(2, 'warranty');
    installFakeCore({ inbox: [paper], failures: { get_page_image: 'pdfUnavailable' } });
    render(<PageCanvas file={paper.view} maxPx={500} width={500} height={500} first />);
    expect(await screen.findByText(NO_PDF)).toBeInTheDocument();
    expect(screen.getByRole('img', { name: NO_PDF })).toBeInTheDocument();
  });

  it('keeps a missing picture inside a small box as a page mark with a name', async () => {
    const paper = fake(3, 'warranty');
    installFakeCore({ inbox: [paper], failures: { get_page_image: 'unreadable' } });
    render(<PageCanvas file={paper.view} maxPx={240} width={34} height={42} first />);
    const mark = await screen.findByRole('img', { name: 'No picture' });
    const caption = mark.querySelector('.page-caption');
    expect(caption?.querySelector('svg')).not.toBeNull();
    expect(caption).not.toHaveTextContent('No picture');
  });

  it('names the small PDF box without spilling its sentence into the mark', async () => {
    const paper = fake(4, 'warranty');
    installFakeCore({ inbox: [paper], failures: { get_page_image: 'pdfUnavailable' } });
    render(<PageCanvas file={paper.view} maxPx={240} width={34} height={42} first />);
    const mark = await screen.findByRole('img', { name: NO_PDF });
    const caption = mark.querySelector('.page-caption');
    expect(caption?.querySelector('svg')).not.toBeNull();
    expect(caption).not.toHaveTextContent(NO_PDF);
  });

  it.each([[240, 1400], [1400, 360]])('shows the %i px picture at once while the %i px one is made', async (had, wanted) => {
    vi.stubGlobal('createImageBitmap', async () => ({ width: 300, height: 400 }));
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const paper = fake(1, 'receipt');
    const core = installFakeCore({ inbox: [paper], pageImage: async () => new ArrayBuffer(1) });
    await loadPage(pageKey(paper.view), 1, had);
    core.hold('get_page_image');
    render(<PageCanvas file={paper.view} maxPx={wanted} width={500} height={500} first />);
    const page = document.querySelector<HTMLElement>('.page')!;
    expect(page.dataset.drawn).toBe('true');
    expect(page.querySelector('canvas')!.width).toBe(300);
    expect(core.called('get_page_image').map((a) => a.maxPx)).toEqual([had, wanted]);
  });
});
