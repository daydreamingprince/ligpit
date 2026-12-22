import { cleanup, render } from '@testing-library/react';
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

describe('PageCanvas', () => {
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
