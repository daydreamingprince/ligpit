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
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function stubPictures() {
  vi.stubGlobal('createImageBitmap', async () => ({ width: 2, height: 2 }));
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
}

async function fillPictureSlots(core: ReturnType<typeof installFakeCore>) {
  const release = core.hold('get_page_image');
  const blockers = ['blocker-0', 'blocker-1', 'blocker-2'].map((key, index) => loadPage(key, 900 + index, 1800));
  await vi.waitFor(() => expect(core.called('get_page_image')).toHaveLength(3));
  return { release, blockers };
}

const NO_PDF = 'This copy of Ligpit can’t open PDFs. Your file is unchanged. Install Ligpit again.';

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

  it('keeps a shared waiting picture for the view that stays', async () => {
    stubPictures();
    const paper = fake(7, 'receipt');
    const core = installFakeCore({ inbox: [paper], pageImage: async () => new ArrayBuffer(1) });
    const { release, blockers } = await fillPictureSlots(core);
    const one = render(<PageCanvas file={paper.view} maxPx={240} width={34} height={42} first />);
    const two = render(<PageCanvas file={paper.view} maxPx={240} width={34} height={42} first />);
    expect(core.called('get_page_image')).toHaveLength(3);
    one.unmount();
    release();
    await Promise.all(blockers);
    await vi.waitFor(() => expect(core.called('get_page_image')).toHaveLength(4));
    await vi.waitFor(() => expect(two.container.querySelector('.page')?.getAttribute('data-drawn')).toBe('true'));
  });

  it('lets an off-screen view leave without cancelling a waiting picture', async () => {
    stubPictures();
    class NeverIntersects {
      observe() {}
      disconnect() {}
      unobserve() {}
      takeRecords() { return []; }
    }
    vi.stubGlobal('IntersectionObserver', NeverIntersects);
    const paper = fake(8, 'receipt');
    const core = installFakeCore({ inbox: [paper], pageImage: async () => new ArrayBuffer(1) });
    const { release, blockers } = await fillPictureSlots(core);
    const wanted = loadPage(pageKey(paper.view), paper.view.id, 240);
    expect(core.called('get_page_image')).toHaveLength(3);
    const offscreen = render(<PageCanvas file={paper.view} maxPx={240} width={34} height={42} />);
    expect(core.called('get_page_image')).toHaveLength(3);
    offscreen.unmount();
    release();
    await Promise.all(blockers);
    expect((await wanted).bitmap).not.toBeNull();
    expect(core.called('get_page_image')).toHaveLength(4);
  });

  it('drops a waiting picture only when the last view leaves', async () => {
    stubPictures();
    const paper = fake(9, 'receipt');
    const core = installFakeCore({ inbox: [paper], pageImage: async () => new ArrayBuffer(1) });
    const { release, blockers } = await fillPictureSlots(core);
    const one = render(<PageCanvas file={paper.view} maxPx={240} width={34} height={42} first />);
    const two = render(<PageCanvas file={paper.view} maxPx={240} width={34} height={42} first />);
    expect(core.called('get_page_image')).toHaveLength(3);
    one.unmount();
    two.unmount();
    release();
    await Promise.all(blockers);
    await new Promise((done) => setTimeout(done, 30));
    expect(core.called('get_page_image')).toHaveLength(3);
  });

  it('drops pictures still waiting when their rows leave', async () => {
    vi.stubGlobal('createImageBitmap', async () => ({ width: 1, height: 1 }));
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null);
    const papers = Array.from({ length: 200 }, (_, index) => fake(index + 1, 'receipt'));
    const core = installFakeCore({ inbox: papers, pageImage: async () => new ArrayBuffer(1) });
    const release = core.hold('get_page_image');
    const { unmount } = render(
      <>{papers.map((paper) => (
        <PageCanvas key={paper.view.id} file={paper.view} maxPx={240} width={34} height={42} first />
      ))}</>,
    );
    expect(core.called('get_page_image')).toHaveLength(3);
    unmount();
    release();
    await new Promise((done) => setTimeout(done, 50));
    expect(core.called('get_page_image')).toHaveLength(3);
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
